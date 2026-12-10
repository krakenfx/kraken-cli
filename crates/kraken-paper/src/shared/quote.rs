use kraken_core::OrderSide;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

/// The best ask and bid of one market. Exact decimal strings on the wire: a
/// fill journals the quote it met, and replay must read back the same digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    #[serde(with = "rust_decimal::serde::str")]
    pub ask: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub bid: Decimal,
}

impl Quote {
    /// `None` unless both sides are positive: a zero or negative top of book
    /// is a broken frame, not a market.
    pub fn checked(ask: Decimal, bid: Decimal) -> Option<Self> {
        (ask > Decimal::ZERO && bid > Decimal::ZERO).then_some(Self { ask, bid })
    }

    pub fn mid(&self) -> Decimal {
        (self.ask + self.bid) / dec!(2)
    }

    pub(crate) fn touch(&self, side: OrderSide) -> Decimal {
        taker_side(side, self.ask, self.bid)
    }

    /// Whether this book fills a limit order on `side` at `limit`.
    pub(crate) fn crosses(&self, side: OrderSide, limit: Decimal) -> bool {
        let touch = self.touch(side);
        touch > Decimal::ZERO && crosses(side, limit, touch)
    }
}

/// What a taker on `side` meets: the ask for a buy, the bid for a sell.
pub(crate) fn taker_side<T>(side: OrderSide, ask: T, bid: T) -> T {
    match side {
        OrderSide::Buy => ask,
        OrderSide::Sell => bid,
    }
}

/// Whether an order on `side` at `limit` meets `price`: a buy at or above it,
/// a sell at or below. The one crossing rule both engines fill by.
pub(crate) fn crosses(side: OrderSide, limit: Decimal, price: Decimal) -> bool {
    match side {
        OrderSide::Buy => limit >= price,
        OrderSide::Sell => limit <= price,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_crosses_at_its_own_price_but_not_a_tick_short() {
        let book = Quote::checked(dec!(101), dec!(99)).unwrap();
        assert!(book.crosses(OrderSide::Buy, dec!(101)));
        assert!(!book.crosses(OrderSide::Buy, dec!(100.99)));
        assert!(book.crosses(OrderSide::Sell, dec!(99)));
        assert!(!book.crosses(OrderSide::Sell, dec!(99.01)));
    }

    #[test]
    fn a_book_with_a_side_at_zero_is_no_quote() {
        assert_eq!(Quote::checked(dec!(1), Decimal::ZERO), None);
        assert_eq!(Quote::checked(dec!(-1), dec!(1)), None);
    }
}
