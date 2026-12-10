//! The market data the engine prices against, and the port it arrives by.

use super::{FuturesError, trade::TriggerSignal, types::Perpetual};
use kraken_core::OrderSide;
use rust_decimal::Decimal;
use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
};

/// The live venue the paper account prices against: the crate's one seam to
/// the outside. The host implements it over whatever client it has.
pub trait MarketFeed: Sync {
    /// Reaches the caller unchanged inside [`crate::Error::Venue`].
    type Error: std::error::Error + Send + Sync + 'static;

    /// Every perpetual the venue lists.
    fn perpetuals(&self) -> impl Future<Output = Result<BTreeSet<Perpetual>, Self::Error>> + Send;

    fn ticker(
        &self,
        symbol: &Perpetual,
    ) -> impl Future<Output = Result<Ticker, Self::Error>> + Send;

    fn order_book(
        &self,
        symbol: &Perpetual,
    ) -> impl Future<Output = Result<OrderBook, Self::Error>> + Send;

    /// The latest relative funding rate per interval.
    fn funding_rate(
        &self,
        symbol: &Perpetual,
    ) -> impl Future<Output = Result<Decimal, Self::Error>> + Send;
}

/// One contract's prices at one moment. The venue can leave out the bid, ask
/// or last; it always quotes the mark and index.
#[derive(Debug, Clone, PartialEq)]
pub struct Ticker {
    pub bid: Option<Decimal>,
    pub ask: Option<Decimal>,
    pub last: Option<Decimal>,
    pub mark: Decimal,
    pub index: Decimal,
}

impl Ticker {
    /// A quote with no positive bid, ask or last cannot fill anything.
    pub(crate) fn is_priced(&self) -> bool {
        [self.last, self.bid, self.ask]
            .into_iter()
            .flatten()
            .any(|p| p > Decimal::ZERO)
    }

    pub(crate) fn trigger_price(&self, signal: TriggerSignal) -> Option<Decimal> {
        trigger_price(signal, Some(self.mark), Some(self.index), self.last)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BookLevel {
    pub price: Decimal,
    pub size: Decimal,
}

/// Either side in any order: Kraken's futures REST lists bids worst first.
/// Empty when the venue gave no book.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderBook {
    pub asks: Vec<BookLevel>,
    pub bids: Vec<BookLevel>,
}

impl OrderBook {
    /// Asks ascending, bids descending: the order a taker walks them in.
    pub(crate) fn best_first(mut self) -> Self {
        self.asks.sort_by_key(|level| level.price);
        self.bids
            .sort_by_key(|level| std::cmp::Reverse(level.price));
        self
    }
}

/// The ticker and book one order is placed against.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Market {
    pub(crate) ticker: Ticker,
    pub(crate) book: OrderBook,
}

impl Market {
    /// The price a taker on `side` fills at; an absent or non-positive one
    /// fills nothing.
    pub(crate) fn touch(&self, side: OrderSide) -> Result<Decimal, FuturesError> {
        crate::taker_side(side, self.ticker.ask, self.ticker.bid)
            .filter(|&price| price > Decimal::ZERO)
            .ok_or(FuturesError::NoMarketPrice)
    }

    /// [`Self::touch`], never past `limit`: the ticker and the book are two
    /// fetches, and a fill the book allows must not price worse than it.
    pub(crate) fn touch_within(
        &self,
        side: OrderSide,
        limit: Decimal,
    ) -> Result<Decimal, FuturesError> {
        let touch = self.touch(side)?;
        Ok(match side {
            OrderSide::Buy => touch.min(limit),
            OrderSide::Sell => touch.max(limit),
        })
    }

    /// The last trade, else the mark, read as [`Marks::last_or_mark`] reads it.
    pub(crate) fn last_or_mark(&self) -> Option<Decimal> {
        self.ticker.trigger_price(TriggerSignal::Last)
    }

    /// The resting liquidity a taker on `side` walks.
    pub(crate) fn contra_levels(&self, side: OrderSide) -> &[BookLevel] {
        match side {
            OrderSide::Buy => &self.book.asks,
            OrderSide::Sell => &self.book.bids,
        }
    }
}

/// Per-symbol prices a reconcile marks the account against. A symbol missing
/// from a map is simply not marked by it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Marks {
    pub(crate) mark: HashMap<Perpetual, Decimal>,
    pub(crate) last: HashMap<Perpetual, Decimal>,
    pub(crate) index: HashMap<Perpetual, Decimal>,
    /// Relative funding rate per interval.
    pub(crate) funding: HashMap<Perpetual, Decimal>,
    /// Held or ordered symbols the venue gave no usable ticker for.
    pub(crate) unpriced: BTreeSet<Perpetual>,
}

impl Marks {
    /// The last trade, else the mark: what a resting order is judged
    /// marketable against.
    pub(crate) fn last_or_mark(&self, symbol: &Perpetual) -> Option<Decimal> {
        self.trigger_price(TriggerSignal::Last, symbol)
    }

    pub(crate) fn trigger_price(
        &self,
        signal: TriggerSignal,
        symbol: &Perpetual,
    ) -> Option<Decimal> {
        trigger_price(
            signal,
            self.mark.get(symbol).copied(),
            self.index.get(symbol).copied(),
            self.last.get(symbol).copied(),
        )
    }
}

/// Last and index fall back to mark when their price is unavailable.
fn trigger_price(
    signal: TriggerSignal,
    mark: Option<Decimal>,
    index: Option<Decimal>,
    last: Option<Decimal>,
) -> Option<Decimal> {
    let positive = |price: Option<Decimal>| price.filter(|&price| price > Decimal::ZERO);
    let mark = positive(mark);
    match signal {
        TriggerSignal::Mark => mark,
        TriggerSignal::Index => positive(index).or(mark),
        TriggerSignal::Last => positive(last).or(mark),
    }
}
