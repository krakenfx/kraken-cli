//! The spot account and its rules: `decide_*` turns a request into the event
//! that would record it, and [`PaperState::apply`] folds events into state.
//! Deciding reads no clock; the caller names the instant.

use super::{
    AccountEvent, DEFAULT_SLIPPAGE_RATE, FeeRates, History, PaperConfig, PaperOrder,
    PaperOrderType, PaperTrade, Quotes, Result, SpotError,
};
use crate::{FillId, IdSequence, OrderId, Quote, Rate, crosses, validate_money};
use chrono::{DateTime, Utc};
use kraken_core::OrderSide;
use kraken_types::VenuePair;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::BTreeMap;

/// Paper order and trade ids are `PAPER-00001` on; the fold re-derives the
/// counter by reading the number back off every id it folds.
const IDS: IdSequence = IdSequence::new("PAPER-");

/// One epoch of a spot account, as folded from its journal. Every change goes
/// through [`Self::apply`], so the journal alone reproduces it.
#[derive(Debug, Clone, PartialEq)]
pub struct PaperState {
    balances: BTreeMap<String, Decimal>,
    reserved: BTreeMap<String, Decimal>,
    open_orders: Vec<PaperOrder>,
    filled_trades: Vec<PaperTrade>,
    cancelled_orders: Vec<PaperOrder>,
    starting_balance: Decimal,
    starting_currency: String,
    simulation_fees: Option<FeeRates>,
    slippage_rate: Rate,
    next_id: u64,
}

/// The fold's starting point before any epoch: what an attach-only journal
/// keeps for the terms it never sets.
impl Default for PaperState {
    fn default() -> Self {
        Self::epoch(dec!(10_000), "USD".to_owned(), None, DEFAULT_SLIPPAGE_RATE)
    }
}

/// A fresh epoch on `config`'s terms: what `Initialized` and `Reset` fold to.
impl From<PaperConfig> for PaperState {
    fn from(config: PaperConfig) -> Self {
        Self::epoch(
            config.balance,
            config.currency.to_uppercase(),
            Some(config.fees),
            config.slippage_rate,
        )
    }
}

impl PaperState {
    fn epoch(
        balance: Decimal,
        currency: String,
        simulation_fees: Option<FeeRates>,
        slippage_rate: Rate,
    ) -> Self {
        Self {
            balances: BTreeMap::from([(currency.clone(), balance)]),
            reserved: BTreeMap::new(),
            open_orders: Vec::new(),
            filled_trades: Vec::new(),
            cancelled_orders: Vec::new(),
            starting_balance: balance,
            starting_currency: currency,
            simulation_fees,
            slippage_rate,
            next_id: 1,
        }
    }

    pub fn balances(&self) -> &BTreeMap<String, Decimal> {
        &self.balances
    }

    pub fn balance(&self, asset: &str) -> Decimal {
        self.balances.get(asset).copied().unwrap_or(Decimal::ZERO)
    }

    /// What resting orders hold of `asset`.
    pub fn reserved(&self, asset: &str) -> Decimal {
        self.reserved.get(asset).copied().unwrap_or(Decimal::ZERO)
    }

    /// The balance less its reservations, never below zero.
    pub fn available_balance(&self, asset: &str) -> Decimal {
        (self.balance(asset) - self.reserved(asset)).max(Decimal::ZERO)
    }

    pub fn open_orders(&self) -> &[PaperOrder] {
        &self.open_orders
    }

    pub fn filled_trades(&self) -> &[PaperTrade] {
        &self.filled_trades
    }

    pub(crate) fn into_open_orders(self) -> Vec<PaperOrder> {
        self.open_orders
    }

    pub fn into_filled_trades(self) -> Vec<PaperTrade> {
        self.filled_trades
    }

    pub fn cancelled_orders(&self) -> &[PaperOrder] {
        &self.cancelled_orders
    }

    /// The equity P&L is measured from: the epoch's capital, or a window
    /// anchor's equity.
    pub fn starting_balance(&self) -> Decimal {
        self.starting_balance
    }

    pub fn starting_currency(&self) -> &str {
        &self.starting_currency
    }

    /// Historical reports use the original terms for an attach-only journal.
    pub fn fees(&self) -> FeeRates {
        self.simulation_fees.unwrap_or(FeeRates::DEFAULT)
    }

    pub(super) fn simulation_fees(&self) -> Result<FeeRates> {
        self.simulation_fees.ok_or(SpotError::MissingSimulationFees)
    }

    pub fn slippage_rate(&self) -> Rate {
        self.slippage_rate
    }

    /// A market order fills at once at the touch, moved by slippage.
    pub fn decide_market_order(
        &self,
        side: OrderSide,
        pair: &VenuePair,
        volume: Decimal,
        quote: Quote,
        at: DateTime<Utc>,
    ) -> Result<PaperTrade> {
        validate_money(volume, "Volume")?;
        validate_money(quote.ask, "Ask")?;
        validate_money(quote.bid, "Bid")?;
        let price = self.taker_price(side, quote);
        self.decide_taker_fill(side, pair, volume, price, quote, at)
    }

    /// A limit `quote` already crosses takes liquidity, as on the venue: it
    /// fills at once at the touch, moved by slippage but never past its
    /// limit. `None` when it rests instead.
    pub fn decide_crossing_limit(
        &self,
        side: OrderSide,
        pair: &VenuePair,
        volume: Decimal,
        limit: Decimal,
        quote: Quote,
        at: DateTime<Utc>,
    ) -> Result<Option<PaperTrade>> {
        validate_money(volume, "Volume")?;
        validate_money(limit, "Price")?;
        // A broken book is no market to take from: the order rests.
        if Quote::checked(quote.ask, quote.bid).is_none() || !quote.crosses(side, limit) {
            return Ok(None);
        }
        validate_money(quote.ask, "Ask")?;
        validate_money(quote.bid, "Bid")?;
        let taker = self.taker_price(side, quote);
        let price = if crosses(side, limit, taker) {
            taker
        } else {
            limit
        };
        let mut trade = self.decide_taker_fill(side, pair, volume, price, quote, at)?;
        trade.order_type = Some(PaperOrderType::Limit);
        Ok(Some(trade))
    }

    /// The touch, moved against the taker by slippage.
    fn taker_price(&self, side: OrderSide, quote: Quote) -> Decimal {
        let slippage = self.slippage_rate.get();
        match side {
            OrderSide::Buy => quote.ask * (Decimal::ONE + slippage),
            OrderSide::Sell => quote.bid * (Decimal::ONE - slippage),
        }
    }

    /// A fill at `price` the moment it is decided, refused when the account
    /// cannot pay for it.
    fn decide_taker_fill(
        &self,
        side: OrderSide,
        pair: &VenuePair,
        volume: Decimal,
        price: Decimal,
        quote: Quote,
        at: DateTime<Utc>,
    ) -> Result<PaperTrade> {
        let symbol = pair.symbol();
        let cost = volume * price;
        let fee = self.simulation_fees()?.taker().fee_on(cost);
        let legs = symbol.legs(side);
        let required = legs.book(volume, cost, fee).spent;
        let available = self.available_balance(legs.spent());
        if available < required {
            let short = legs.spent().to_owned();
            return Err(match side {
                OrderSide::Buy => SpotError::CashShort {
                    currency: short,
                    available,
                    required,
                },
                OrderSide::Sell => SpotError::BalanceShort {
                    asset: short,
                    available,
                    required,
                },
            });
        }

        Ok(PaperTrade {
            id: FillId::from(self.peek_id(1)),
            order_id: OrderId::from(self.peek_id(0)),
            pair: pair.venue().to_owned(),
            base: symbol.base().to_owned(),
            quote: symbol.quote().to_owned(),
            side,
            volume,
            price,
            fee,
            cost,
            filled_at: at,
            reference_quote: Some(quote),
            order_type: None,
        })
    }

    /// A limit order rests, holding what a fill would spend: a buy its
    /// notional plus fee, a sell its base volume.
    pub fn decide_limit_order(
        &self,
        side: OrderSide,
        pair: &VenuePair,
        volume: Decimal,
        price: Decimal,
        at: DateTime<Utc>,
    ) -> Result<PaperOrder> {
        validate_money(volume, "Volume")?;
        validate_money(price, "Price")?;

        let symbol = pair.symbol();
        let legs = symbol.legs(side);
        let cost = volume * price;
        let reserved_amount = legs
            .book(volume, cost, self.simulation_fees()?.resting_fee(cost))
            .spent;
        let reserved_asset = legs.spent().to_owned();
        let available = self.available_balance(&reserved_asset);
        if available < reserved_amount {
            return Err(SpotError::BalanceShort {
                asset: reserved_asset,
                available,
                required: reserved_amount,
            });
        }

        Ok(PaperOrder {
            id: OrderId::from(self.peek_id(0)),
            pair: pair.venue().to_owned(),
            base: symbol.base().to_owned(),
            quote: symbol.quote().to_owned(),
            side,
            volume,
            price,
            order_type: PaperOrderType::Limit,
            reserved_asset,
            reserved_amount,
            created_at: at,
        })
    }

    pub fn decide_cancel(&self, id: &OrderId) -> Result<PaperOrder> {
        self.open_orders
            .iter()
            .find(|o| o.id == *id)
            .cloned()
            .ok_or_else(|| SpotError::OrderNotFound { id: id.clone() })
    }

    /// The resting orders `quotes` cross, filled at their own price in
    /// submission order.
    pub fn decide_pending_fills(&self, quotes: &Quotes, at: DateTime<Utc>) -> Vec<PaperTrade> {
        let Some(fees) = self.simulation_fees else {
            return Vec::new();
        };
        let mut fills = Vec::new();
        for order in &self.open_orders {
            let Some(quote) = order.symbol().ok().and_then(|s| quotes.get(&s)) else {
                continue;
            };
            if !order.crosses(quote) {
                continue;
            }
            let cost = order.volume * order.price;
            fills.push(PaperTrade {
                id: FillId::from(self.peek_id(fills.len() as u64)),
                order_id: order.id.clone(),
                pair: order.pair.clone(),
                base: order.base.clone(),
                quote: order.quote_asset().to_owned(),
                side: order.side,
                volume: order.volume,
                price: order.price,
                fee: fees.resting_fee(cost),
                cost,
                filled_at: at,
                reference_quote: Quote::checked(quote.ask, quote.bid),
                order_type: None,
            });
        }
        fills
    }

    /// Fold one event: pure bookkeeping from its recorded outputs, since
    /// `decide_*` did the validating. Observational events change nothing.
    pub fn apply(&mut self, event: &AccountEvent) {
        match event {
            AccountEvent::Initialized(config) | AccountEvent::Reset(config) => {
                *self = Self::from(config.clone());
            }
            AccountEvent::OrderSubmitted { order } => {
                *self
                    .reserved
                    .entry(order.reserved_asset.clone())
                    .or_default() += order.reserved_amount;
                self.advance_id_past(order.id.as_str());
                self.open_orders.push(order.clone());
            }
            AccountEvent::OrderFilled { trade } => {
                let legs = trade.legs();
                let paper_funding = self.release_open(&trade.order_id).and_then(|order| {
                    // Only the simulator actually funded a legacy qualified reservation.
                    // A venue fill debits the asset the venue reported.
                    IDS.number(trade.id.as_str()).map(|_| order.reserved_asset)
                });
                let spent_asset = paper_funding.unwrap_or_else(|| legs.spent().to_owned());
                let booked = legs.book(trade.volume, trade.cost, trade.fee);
                *self.balances.entry(spent_asset).or_default() -= booked.spent;
                *self.balances.entry(legs.acquired().to_owned()).or_default() += booked.acquired;
                self.advance_id_past(trade.order_id.as_str());
                self.advance_id_past(trade.id.as_str());
                self.filled_trades.push(trade.clone());
            }
            AccountEvent::OrderCancelled { order } => {
                if let Some(removed) = self.release_open(&order.id) {
                    self.cancelled_orders.push(removed);
                }
            }
            AccountEvent::OrderReservationReleased { order_id } => {
                self.release_open(order_id);
            }
            // The venue is the truth in live mode: the mirror adopts its
            // balances wholesale, leaving the local orders and fills it
            // reconciles against.
            AccountEvent::Attached(snapshot) | AccountEvent::Reconciled(snapshot) => {
                self.balances.clone_from(&snapshot.balances);
                // A window-opening snapshot re-anchors P&L at its own equity
                // and restores the account's rates; a plain attach has none.
                if let (AccountEvent::Attached(_), Some(anchor)) = (event, &snapshot.anchor) {
                    self.starting_balance = anchor.equity;
                    self.starting_currency = anchor.currency.clone();
                    self.simulation_fees = Some(anchor.fees);
                    self.slippage_rate = anchor.slippage_rate;
                }
            }
            AccountEvent::Command(_)
            | AccountEvent::OrderRejected(_)
            | AccountEvent::FillSourceChanged { .. }
            | AccountEvent::Unknown => {}
        }
    }

    fn release_open(&mut self, id: &OrderId) -> Option<PaperOrder> {
        let at = self.open_orders.iter().position(|o| o.id == *id)?;
        let order = self.open_orders.remove(at);
        if let Some(reserved) = self.reserved.get_mut(&order.reserved_asset) {
            *reserved = (*reserved - order.reserved_amount).max(Decimal::ZERO);
        }
        Some(order)
    }

    /// The id `offset` allocations ahead of the counter. Deciding only peeks;
    /// folding advances past every id it sees, so ids never collide.
    fn peek_id(&self, offset: u64) -> String {
        IDS.id(self.next_id + offset)
    }

    /// A damaged id at `u64::MAX` cannot advance the counter; it is skipped.
    fn advance_id_past(&mut self, id: &str) {
        if let Some(next) = IDS.number(id).and_then(|n| n.checked_add(1)) {
            self.next_id = self.next_id.max(next);
        }
    }
}

impl From<PaperState> for History {
    fn from(state: PaperState) -> Self {
        Self {
            trades: state.filled_trades,
            cancelled: state.cancelled_orders,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::fixtures::{costless, quotes, rate};

    fn at() -> DateTime<Utc> {
        DateTime::UNIX_EPOCH
    }

    fn account(balance: Decimal, currency: &str) -> PaperState {
        PaperState::from(PaperConfig {
            fees: FeeRates::DEFAULT,
            ..costless(balance, currency)
        })
    }

    #[test]
    fn the_replay_seed_cannot_simulate_orders_without_fee_terms() {
        let mut state = PaperState::default();
        let price = dec!(100);
        assert!(matches!(
            fill_market(
                &mut state,
                OrderSide::Buy,
                "BTCUSD",
                Decimal::ONE,
                (price, price)
            ),
            Err(SpotError::MissingSimulationFees)
        ));
        assert!(matches!(
            rest_limit(&mut state, OrderSide::Buy, "BTCUSD", Decimal::ONE, price),
            Err(SpotError::MissingSimulationFees)
        ));
    }

    #[test]
    fn an_attach_only_history_still_books_the_fee_recorded_on_a_fill() {
        let mut historical = PaperState::default();
        historical.apply(&AccountEvent::Attached(crate::spot::fixtures::mirror(&[(
            "USD",
            dec!(1_000),
        )])));
        let mut original = account(dec!(1_000), "USD");
        let trade = fill_market(
            &mut original,
            OrderSide::Buy,
            "BTCUSD",
            Decimal::ONE,
            (dec!(100), dec!(100)),
        )
        .unwrap();
        historical.apply(&AccountEvent::OrderFilled { trade });
        assert_eq!(historical.balances(), original.balances());
        assert_eq!(historical.filled_trades(), original.filled_trades());
        assert!(matches!(
            historical.simulation_fees(),
            Err(SpotError::MissingSimulationFees)
        ));
    }

    /// `line` with every leg under a legacy code, as `XDG` is written by a
    /// build from before it read as `DOGE`.
    fn under_old_codes(line: &str) -> String {
        let old = line
            .replace(r#""base":"DOGE""#, r#""base":"XDG""#)
            .replace(r#""quote":"USD""#, r#""quote":"ZUSD""#)
            .replace(r#""reserved_asset":"DOGE""#, r#""reserved_asset":"XDG""#)
            .replace(r#""reserved_asset":"USD""#, r#""reserved_asset":"ZUSD""#);
        assert!(
            !old.contains(r#""DOGE""#) && !old.contains(r#""USD""#),
            "{old}"
        );
        old
    }

    /// Regression: a journal written while `XDG` was the code keeps its `XDG`
    /// legs; read back, they fold into `DOGE`, so the coin can be sold.
    #[test]
    fn legs_journaled_under_old_codes_fold_into_todays() {
        let mut written = account(dec!(1_000), "USD");
        let quote = (dec!(0.1), dec!(0.1));
        let trade =
            fill_market(&mut written, OrderSide::Buy, "DOGE/USD", dec!(100), quote).unwrap();
        let line = serde_json::to_string(&AccountEvent::OrderFilled { trade }).unwrap();
        let mut read = account(dec!(1_000), "USD");
        read.apply(&serde_json::from_str(&under_old_codes(&line)).unwrap());
        assert_eq!(read, written);
        assert!(fill_market(&mut read, OrderSide::Sell, "DOGE/USD", dec!(50), quote).is_ok());
    }

    /// A resting order journaled under old codes reserves, and settles into,
    /// what the same order under today's does: on a sell its coins cannot be
    /// sold twice.
    #[test]
    fn an_order_journaled_under_old_codes_rests_and_settles_as_todays() {
        for side in [OrderSide::Buy, OrderSide::Sell] {
            let price = dec!(0.1);
            let mut written = account(dec!(1_000), "USD");
            fill_market(
                &mut written,
                OrderSide::Buy,
                "DOGE/USD",
                dec!(100),
                (price, price),
            )
            .unwrap();
            let order = written
                .decide_limit_order(side, &"DOGE/USD".parse().unwrap(), dec!(50), price, at())
                .unwrap();
            let submitted = AccountEvent::OrderSubmitted { order };
            let line = under_old_codes(&serde_json::to_string(&submitted).unwrap());
            let mut read = written.clone();
            written.apply(&submitted);
            read.apply(&serde_json::from_str(&line).unwrap());
            assert_eq!(read, written, "{side:?} rests");
            let crossing = quotes("DOGE/USD", price, price);
            settle(&mut written, &crossing);
            assert_eq!(settle(&mut read, &crossing).len(), 1, "{side:?}");
            assert_eq!(read, written, "{side:?} settles");
        }
    }

    /// Regression: a workspace funded with `--currency XDG` seeded its capital
    /// under `XDG`, so a `DOGE/USD` sell found nothing to sell.
    #[test]
    fn an_epoch_funded_under_an_old_code_seeds_todays() {
        let line = serde_json::to_string(&AccountEvent::Initialized(costless(dec!(1_000), "XDG")))
            .unwrap();
        assert!(line.contains(r#""currency":"XDG""#), "{line}");
        let mut state = PaperState::default();
        state.apply(&serde_json::from_str(&line).unwrap());
        assert_eq!(state.starting_currency(), "DOGE");
        let quote = (dec!(0.1), dec!(0.1));
        assert!(fill_market(&mut state, OrderSide::Sell, "DOGE/USD", dec!(100), quote).is_ok());
    }

    /// Decide and fold, as a command does.
    fn fill_market(
        state: &mut PaperState,
        side: OrderSide,
        pair: &str,
        volume: Decimal,
        (ask, bid): (Decimal, Decimal),
    ) -> Result<PaperTrade> {
        let trade =
            state.decide_market_order(side, &pair.parse()?, volume, Quote { ask, bid }, at())?;
        state.apply(&AccountEvent::OrderFilled {
            trade: trade.clone(),
        });
        Ok(trade)
    }

    fn rest_limit(
        state: &mut PaperState,
        side: OrderSide,
        pair: &str,
        volume: Decimal,
        price: Decimal,
    ) -> Result<OrderId> {
        let order = state.decide_limit_order(side, &pair.parse()?, volume, price, at())?;
        let id = order.id.clone();
        state.apply(&AccountEvent::OrderSubmitted { order });
        Ok(id)
    }

    /// One BTC bought for next to nothing, so a sell has something to sell.
    fn holding_btc(mut state: PaperState) -> PaperState {
        let dust = (dec!(0.01), dec!(0.01));
        fill_market(&mut state, OrderSide::Buy, "BTCUSD", dec!(1), dust).unwrap();
        state
    }

    fn cancel(state: &mut PaperState, id: &OrderId) -> Result<PaperOrder> {
        let order = state.decide_cancel(id)?;
        state.apply(&AccountEvent::OrderCancelled {
            order: order.clone(),
        });
        Ok(order)
    }

    fn settle(state: &mut PaperState, quotes: &Quotes) -> Vec<PaperTrade> {
        let fills = state.decide_pending_fills(quotes, at());
        for trade in &fills {
            state.apply(&AccountEvent::OrderFilled {
                trade: trade.clone(),
            });
        }
        fills
    }

    #[test]
    fn a_reset_starts_a_clean_epoch_on_its_terms() {
        let mut state = account(dec!(10_000), "USD");
        let usd = (dec!(50_000), dec!(49_900));
        fill_market(&mut state, OrderSide::Buy, "BTCUSD", dec!(0.01), usd).unwrap();
        rest_limit(&mut state, OrderSide::Buy, "BTCUSD", dec!(0.01), dec!(1)).unwrap();

        state.apply(&AccountEvent::Reset(PaperConfig {
            fees: FeeRates::DEFAULT,
            ..costless(dec!(5_000), "eur")
        }));
        assert_eq!(state, account(dec!(5_000), "EUR"));
    }

    #[test]
    fn a_market_buy_pays_notional_plus_fee_from_the_quote_currency() {
        let mut state = account(dec!(10_000), "USD");
        let trade = fill_market(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            (dec!(50_000), dec!(49_900)),
        )
        .unwrap();
        assert_eq!((trade.price, trade.cost), (dec!(50_000), dec!(5_000)));
        assert_eq!(trade.fee, dec!(40), "0.80% taker");
        assert_eq!(state.balance("USD"), dec!(4_960));
        assert_eq!(state.balance("BTC"), dec!(0.1));
    }

    #[test]
    fn a_market_sell_receives_proceeds_less_fee_at_the_bid() {
        let mut state = account(dec!(10_000), "USD");
        fill_market(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(1),
            (dec!(0.01), dec!(0.01)),
        )
        .unwrap();
        let usd_before = state.balance("USD");
        let trade = fill_market(
            &mut state,
            OrderSide::Sell,
            "BTCUSD",
            dec!(0.5),
            (dec!(50_000), dec!(48_000)),
        )
        .unwrap();
        assert_eq!((trade.price, trade.cost), (dec!(48_000), dec!(24_000)));
        assert_eq!(state.balance("BTC"), dec!(0.5));
        assert_eq!(state.balance("USD") - usd_before, dec!(24_000) - trade.fee);
    }

    /// Slippage moves a buy above the ask and a sell below the bid.
    #[test]
    fn slippage_moves_the_fill_against_the_taker() {
        for (side, expected) in [
            (OrderSide::Buy, dec!(50_050)),
            (OrderSide::Sell, dec!(49_950)),
        ] {
            let mut state = PaperState::from(PaperConfig {
                slippage_rate: rate(dec!(0.001)),
                ..costless(dec!(100_000), "USD")
            });
            if side == OrderSide::Sell {
                fill_market(
                    &mut state,
                    OrderSide::Buy,
                    "BTCUSD",
                    dec!(1),
                    (dec!(1), dec!(1)),
                )
                .unwrap();
            }
            let trade = fill_market(
                &mut state,
                side,
                "BTCUSD",
                dec!(0.1),
                (dec!(50_000), dec!(50_000)),
            )
            .unwrap();
            assert_eq!(trade.price, expected, "{side}");
            let quote = trade.reference_quote.unwrap();
            assert_eq!(quote.ask, dec!(50_000), "the raw book, before slippage");
        }
    }

    #[test]
    fn a_short_balance_is_refused_without_touching_state() {
        for (side, short) in [
            (OrderSide::Buy, "Insufficient USD"),
            (OrderSide::Sell, "Insufficient BTC"),
        ] {
            let mut state = account(dec!(100), "USD");
            let before = state.clone();
            let err = fill_market(
                &mut state,
                side,
                "BTCUSD",
                dec!(0.1),
                (dec!(50_000), dec!(49_900)),
            )
            .unwrap_err();
            assert!(err.to_string().contains(short), "{side}: {err}");
            assert_eq!(state, before);
        }
    }

    /// The money guard sits before any arithmetic, so no input can overflow.
    #[test]
    fn unpriceable_input_is_refused_at_the_money_guard() {
        let huge = dec!(9_000_000_000_000_000_000_000_000_000);
        let state = account(dec!(10_000), "USD");
        let pair: VenuePair = "BTCUSD".parse().unwrap();
        let market = |volume, ask, bid| {
            state.decide_market_order(OrderSide::Buy, &pair, volume, Quote { ask, bid }, at())
        };
        let limit =
            |volume, price| state.decide_limit_order(OrderSide::Buy, &pair, volume, price, at());
        let refusals = [
            (
                "zero volume",
                market(dec!(0), dec!(50_000), dec!(49_900)).map(drop),
                "positive",
            ),
            (
                "negative volume",
                market(dec!(-1), dec!(50_000), dec!(49_900)).map(drop),
                "positive",
            ),
            (
                "zero ask",
                market(dec!(0.001), dec!(0), dec!(49_990)).map(drop),
                "positive",
            ),
            (
                "zero bid",
                market(dec!(0.001), dec!(50_000), dec!(0)).map(drop),
                "positive",
            ),
            (
                "huge volume",
                market(huge, dec!(50_000), dec!(49_900)).map(drop),
                "at most",
            ),
            (
                "zero limit volume",
                limit(dec!(0), dec!(50_000)).map(drop),
                "positive",
            ),
            (
                "zero limit price",
                limit(dec!(0.1), dec!(0)).map(drop),
                "positive",
            ),
            (
                "huge limit",
                limit(dec!(10_000_000_000_000_000), dec!(10_000_000_000_000_000)).map(drop),
                "at most",
            ),
        ];
        for (case, result, text) in refusals {
            let err = result.unwrap_err();
            assert!(err.to_string().contains(text), "{case}: {err}");
        }
    }

    #[test]
    fn a_limit_order_reserves_what_its_fill_would_spend() {
        let mut state = account(dec!(10_000), "USD");
        fill_market(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(1),
            (dec!(0.01), dec!(0.01)),
        )
        .unwrap();
        rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(45_000),
        )
        .unwrap();
        rest_limit(
            &mut state,
            OrderSide::Sell,
            "BTCUSD",
            dec!(0.5),
            dec!(55_000),
        )
        .unwrap();
        assert_eq!(
            state.reserved("USD"),
            dec!(4_518),
            "notional plus the 0.40% maker fee"
        );
        assert_eq!(state.reserved("BTC"), dec!(0.5));
        assert_eq!(state.available_balance("BTC"), dec!(0.5));
    }

    #[test]
    fn a_limit_order_cannot_commit_reserved_funds_twice() {
        let mut state = account(dec!(10_000), "USD");
        rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(45_000),
        )
        .unwrap();
        let err = rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.2),
            dec!(45_000),
        );
        assert!(err.is_err());
        assert_eq!(state.open_orders().len(), 1);
    }

    #[test]
    fn a_cancel_releases_the_reservation() {
        let mut state = account(dec!(10_000), "USD");
        let id = rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(45_000),
        )
        .unwrap();
        assert_eq!(cancel(&mut state, &id).unwrap().id, id);
        assert!(state.open_orders().is_empty());
        assert_eq!(state.reserved("USD"), dec!(0));
        assert_eq!(state.available_balance("USD"), dec!(10_000));
        assert!(cancel(&mut state, &OrderId::from("PAPER-99999")).is_err());
    }

    #[test]
    fn a_resting_limit_fill_pays_the_maker_rate() {
        let mut state = account(dec!(100_000), "USD");
        rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(45_000),
        )
        .unwrap();
        let fills = settle(&mut state, &quotes("BTCUSD", dec!(44_900), dec!(44_800)));
        assert_eq!(fills[0].fee, dec!(18), "0.40% of 4,500");
    }

    #[test]
    fn a_limit_the_book_crosses_at_placement_pays_the_taker_rate() {
        let state = account(dec!(100_000), "USD");
        let pair: VenuePair = "BTCUSD".parse().unwrap();
        let book = Quote {
            ask: dec!(50_000),
            bid: dec!(49_990),
        };
        let crossing = state
            .decide_crossing_limit(OrderSide::Buy, &pair, dec!(0.1), dec!(60_000), book, at())
            .unwrap()
            .unwrap();
        assert_eq!(crossing.fee, dec!(40), "0.80% of 5,000");
    }

    /// Resting it would let the next settle fill it at the maker rate the
    /// crossing fill does not pay.
    #[test]
    fn a_crossing_limit_buy_funded_for_the_maker_hold_alone_is_refused() {
        let state = account(dec!(1_004), "USD");
        let pair: VenuePair = "BTCUSD".parse().unwrap();
        state
            .decide_limit_order(OrderSide::Buy, &pair, dec!(1), dec!(1_000), at())
            .expect("1,004 covers the maker hold of 1,000 + 0.40%");
        let book = Quote {
            ask: dec!(999.5),
            bid: dec!(999),
        };
        let err = state
            .decide_crossing_limit(OrderSide::Buy, &pair, dec!(1), dec!(1_000), book, at())
            .unwrap_err();
        assert!(
            matches!(err, SpotError::CashShort { required, .. } if required == dec!(1_007.496)),
            "999.5 + 0.80% taker: {err}"
        );
    }

    #[test]
    fn a_resting_order_waits_for_a_crossing_quote() {
        let mut state = account(dec!(10_000), "USD");
        rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(45_000),
        )
        .unwrap();
        // Above the limit, unquoted, and a broken frame with no ask.
        let unfilling = [
            quotes("BTCUSD", dec!(46_000), dec!(45_900)),
            Quotes::new(),
            quotes("BTCUSD", dec!(0), dec!(45_900)),
        ];
        for unfilling in unfilling {
            assert!(settle(&mut state, &unfilling).is_empty());
        }
        assert_eq!(state.open_orders().len(), 1);
    }

    #[test]
    fn crossed_orders_fill_in_submission_order_and_leave_the_rest() {
        let mut state = account(dec!(100_000), "USD");
        rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(45_000),
        )
        .unwrap();
        rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.2),
            dec!(44_000),
        )
        .unwrap();
        let deep = rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.1),
            dec!(30_000),
        )
        .unwrap();
        let fills = settle(&mut state, &quotes("BTCUSD", dec!(43_000), dec!(42_900)));
        let volumes: Vec<Decimal> = fills.iter().map(|f| f.volume).collect();
        assert_eq!(volumes, [dec!(0.1), dec!(0.2)]);
        assert_eq!(cancel(&mut state, &deep).unwrap().id, deep);
        assert!(state.open_orders().is_empty());
    }

    /// Regression: a buy limit at 1,000,000 with the ask at 64,800 rested and
    /// later filled at 1,000,000.
    #[test]
    fn a_limit_the_book_already_crosses_fills_at_the_touch_not_its_limit() {
        let state = holding_btc(account(dec!(100_000), "USD"));
        let pair: VenuePair = "BTCUSD".parse().unwrap();
        let book = Quote {
            ask: dec!(64_800),
            bid: dec!(64_790),
        };
        for (side, limit, touch) in [
            (OrderSide::Buy, dec!(1_000_000), dec!(64_800)),
            (OrderSide::Sell, dec!(1), dec!(64_790)),
        ] {
            let trade = state
                .decide_crossing_limit(side, &pair, dec!(0.001), limit, book, at())
                .unwrap()
                .unwrap();
            assert_eq!(trade.price, touch, "{side}");
            assert_eq!(trade.reference_quote, Some(book), "{side}");
        }
    }

    #[test]
    fn slippage_never_moves_a_crossing_limit_past_its_limit() {
        let state = holding_btc(PaperState::from(PaperConfig {
            slippage_rate: rate(dec!(0.001)),
            ..costless(dec!(100_000), "USD")
        }));
        let pair: VenuePair = "BTCUSD".parse().unwrap();
        let book = Quote {
            ask: dec!(50_000),
            bid: dec!(50_000),
        };
        for (side, limit, expected) in [
            (OrderSide::Buy, dec!(50_010), dec!(50_010)),
            (OrderSide::Buy, dec!(60_000), dec!(50_050)),
            (OrderSide::Sell, dec!(49_990), dec!(49_990)),
            (OrderSide::Sell, dec!(40_000), dec!(49_950)),
        ] {
            let trade = state
                .decide_crossing_limit(side, &pair, dec!(0.1), limit, book, at())
                .unwrap()
                .unwrap();
            assert_eq!(trade.price, expected, "{side} at {limit}");
        }
    }

    #[test]
    fn a_limit_short_of_the_touch_or_facing_a_broken_book_rests() {
        let state = account(dec!(100_000), "USD");
        let pair: VenuePair = "BTCUSD".parse().unwrap();
        let resting = [
            (dec!(45_000), dec!(46_000), dec!(45_900)),
            (dec!(45_000), dec!(44_000), dec!(0)),
        ];
        for (limit, ask, bid) in resting {
            let quote = Quote { ask, bid };
            let crossing = state
                .decide_crossing_limit(OrderSide::Buy, &pair, dec!(0.1), limit, quote, at())
                .unwrap();
            assert_eq!(crossing, None, "ask {ask}, bid {bid}");
        }
    }

    /// A resting limit fills at its own price; the quote that crossed it is
    /// kept as the reference, and a degenerate side keeps no reference at all.
    #[test]
    fn a_limit_fill_records_the_crossing_quote_not_its_price() {
        let cases = [
            (
                OrderSide::Buy,
                dec!(45_000),
                dec!(44_500),
                dec!(44_400),
                true,
            ),
            (
                OrderSide::Sell,
                dec!(55_000),
                dec!(55_500),
                dec!(55_450),
                true,
            ),
            (OrderSide::Buy, dec!(45_000), dec!(44_500), dec!(0), false),
        ];
        for (side, limit, ask, bid, quoted) in cases {
            let mut state = account(dec!(100_000), "USD");
            fill_market(
                &mut state,
                OrderSide::Buy,
                "BTCUSD",
                dec!(1),
                (dec!(0.01), dec!(0.01)),
            )
            .unwrap();
            rest_limit(&mut state, side, "BTCUSD", dec!(0.5), limit).unwrap();
            let fills = settle(&mut state, &quotes("BTCUSD", ask, bid));
            assert_eq!(fills.len(), 1, "{side} at {limit}");
            assert_eq!(fills[0].price, limit);
            assert_eq!(
                fills[0].reference_quote,
                quoted.then_some(Quote { ask, bid })
            );
        }
    }

    /// Regression: an XBT-quoted pair read its quote as XBT, so a BTC account
    /// had nothing to pay with.
    #[test]
    fn an_xbt_quoted_buy_pays_from_the_btc_balance() {
        let state = account(dec!(1), "BTC");
        let quote = Quote {
            ask: dec!(0.03),
            bid: dec!(0.0299),
        };
        let trade = state
            .decide_market_order(
                OrderSide::Buy,
                &"ETH/XBT".parse().unwrap(),
                dec!(1),
                quote,
                at(),
            )
            .unwrap();
        assert_eq!((trade.base.as_str(), trade.quote.as_str()), ("ETH", "BTC"));
    }

    fn legacy_retail_order(
        id: &str,
        side: OrderSide,
        funding: &str,
        reserved: Decimal,
    ) -> AccountEvent {
        serde_json::from_value(serde_json::json!({
            "event": "order_submitted", "order": {
                "id": id, "pair": "XBTUSD:BTNL", "base": "BTC", "quote": "USD:BTNL",
                "side": side, "volume": "1", "price": "100", "order_type": "limit",
                "reserved_asset": funding, "reserved_amount": reserved.to_string(),
                "created_at": "2026-01-01T00:00:00Z"
            }
        }))
        .unwrap()
    }

    #[test]
    fn a_legacy_retail_fill_spends_its_reservation_and_credits_the_settlement_asset() {
        for (side, funding, reserved, received, credit) in [
            (OrderSide::Buy, "USD:BTNL", dec!(100), "BTC", dec!(1)),
            (OrderSide::Sell, "BTC", dec!(1), "USD", dec!(100)),
        ] {
            let mut state = PaperState::from(costless(dec!(500), funding));
            let submitted = legacy_retail_order("PAPER-00001", side, funding, reserved);
            state.apply(&submitted);
            assert_eq!(state.reserved(funding), reserved);
            let fills = settle(&mut state, &quotes("BTC/USD:BTNL", dec!(100), dec!(100)));
            assert_eq!(fills.len(), 1);
            assert_eq!(fills[0].quote, "USD");
            assert_eq!(state.reserved(funding), Decimal::ZERO);
            assert_eq!(state.balance(funding), dec!(500) - reserved);
            assert_eq!(state.balance(received), credit);
            assert_eq!(state.balances().len(), 2);
        }
    }

    #[test]
    fn a_legacy_mirror_releases_its_reservation_but_debits_the_venue_asset() {
        let venue_order_id = "OAAAAA-BBBBB-CCCCCC";
        for fill_id in ["OAAAAA-BBBBB-CCCCCC:fill", "TAAAAA-BBBBB-CCCCCC"] {
            let mut state = PaperState::default();
            state.apply(&AccountEvent::Attached(crate::spot::fixtures::mirror(&[(
                "USD",
                dec!(500),
            )])));
            state.apply(&legacy_retail_order(
                venue_order_id,
                OrderSide::Buy,
                "USD:BTNL",
                dec!(100),
            ));
            assert_eq!(state.reserved("USD:BTNL"), dec!(100));
            let fill = serde_json::from_value(serde_json::json!({
                "event": "order_filled", "trade": {
                    "id": fill_id, "order_id": venue_order_id, "pair": "XBTUSD:BTNL",
                    "base": "BTC", "quote": "USD", "side": "buy", "volume": "1",
                    "price": "100", "fee": "0", "cost": "100", "filled_at": "2026-01-01T01:00:00Z"
                }
            }))
            .unwrap();
            state.apply(&fill);
            assert_eq!(state.reserved("USD:BTNL"), Decimal::ZERO);
            assert_eq!(
                state.balances(),
                &BTreeMap::from([("BTC".into(), dec!(1)), ("USD".into(), dec!(400))])
            );
        }
    }

    #[test]
    fn a_legacy_spelling_books_the_canonical_asset() {
        let mut state = account(dec!(100_000), "USD");
        let book = (dec!(50_000), dec!(49_900));
        fill_market(&mut state, OrderSide::Buy, "XXBTZUSD", dec!(0.1), book).unwrap();
        fill_market(&mut state, OrderSide::Sell, "BTCUSD", dec!(0.05), book).unwrap();
        assert_eq!(state.balance("BTC"), dec!(0.05));
        assert!(!state.balances().contains_key("XBT") && !state.balances().contains_key("XXBT"));
    }

    /// A journal is just a file: a damaged id at the counter's ceiling folds
    /// without overflowing and leaves the counter where it was.
    #[test]
    fn a_damaged_id_at_the_ceiling_does_not_overflow_the_counter() {
        let mut state = account(dec!(10_000), "USD");
        let mut order = state
            .decide_limit_order(
                OrderSide::Buy,
                &"BTCUSD".parse().unwrap(),
                dec!(0.01),
                dec!(1),
                at(),
            )
            .unwrap();
        order.id = OrderId::from(format!("PAPER-{}", u64::MAX));
        state.apply(&AccountEvent::OrderSubmitted { order });
        assert_eq!(state.peek_id(0), "PAPER-00001");
    }

    #[test]
    fn ids_count_up_from_one_across_orders_and_fills() {
        let mut state = account(dec!(100_000), "USD");
        let first = rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.01),
            dec!(40_000),
        )
        .unwrap();
        let second = rest_limit(
            &mut state,
            OrderSide::Buy,
            "BTCUSD",
            dec!(0.01),
            dec!(39_000),
        )
        .unwrap();
        let fill = settle(&mut state, &quotes("BTCUSD", dec!(38_000), dec!(37_900)));
        assert_eq!(
            (first.as_str(), second.as_str()),
            ("PAPER-00001", "PAPER-00002")
        );
        assert_eq!(fill[0].id.as_str(), "PAPER-00003");
        assert_eq!(fill[1].id.as_str(), "PAPER-00004");
    }
}
