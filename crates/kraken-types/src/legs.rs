//! Not in the SDK: which leg of a pair an order spends and which it acquires,
//! and what a fill books on each — the one rule every ledger books by.

use crate::trade::Side;
use rust_decimal::Decimal;

/// A pair's legs as one side of an order meets them: a buy spends the quote to
/// acquire the base, a sell the reverse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Legs<'a> {
    side: Side,
    base: &'a str,
    quote: &'a str,
}

/// What one fill moves on each leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Booking {
    pub spent: Decimal,
    pub acquired: Decimal,
}

impl<'a> Legs<'a> {
    #[must_use]
    pub fn new(side: Side, base: &'a str, quote: &'a str) -> Self {
        Self { side, base, quote }
    }

    #[must_use]
    pub fn spent(&self) -> &'a str {
        match self.side {
            Side::Buy => self.quote,
            Side::Sell => self.base,
        }
    }

    #[must_use]
    pub fn acquired(&self) -> &'a str {
        match self.side {
            Side::Buy => self.base,
            Side::Sell => self.quote,
        }
    }

    /// The fee is the trader's either way: paid on top of a buy's cost, taken
    /// off a sell's proceeds.
    #[must_use]
    pub fn book(&self, volume: Decimal, cost: Decimal, fee: Decimal) -> Booking {
        match self.side {
            Side::Buy => Booking {
                spent: cost + fee,
                acquired: volume,
            },
            Side::Sell => Booking {
                spent: volume,
                acquired: cost - fee,
            },
        }
    }

    /// What an order of `volume` commits of its spent leg at `price`, fee
    /// excluded. `None` when that leg is the quote and no price is known.
    #[must_use]
    pub fn commitment(&self, volume: Decimal, price: Option<Decimal>) -> Option<Decimal> {
        match self.side {
            Side::Buy => price.map(|price| volume.saturating_mul(price)),
            Side::Sell => Some(volume),
        }
    }

    /// The most an order of `volume` at `price` pays into its acquired leg,
    /// fee excluded. `None` when that leg is the quote and no price is known:
    /// a market sell's proceeds are unknown until it fills.
    #[must_use]
    pub fn acquirable(&self, volume: Decimal, price: Option<Decimal>) -> Option<Decimal> {
        match self.side {
            Side::Buy => Some(volume),
            Side::Sell => price.map(|price| volume.saturating_mul(price)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn side() -> impl Strategy<Value = Side> {
        prop_oneof![Just(Side::Buy), Just(Side::Sell)]
    }

    fn amount() -> impl Strategy<Value = Decimal> {
        (1i64..1_000_000_000, 0u32..8).prop_map(|(units, scale)| Decimal::new(units, scale))
    }

    proptest! {
        /// A buy never acquires the quote, a sell never the base, and no order
        /// spends what it acquires.
        #[test]
        fn an_order_acquires_the_leg_it_does_not_spend(
            side in side(),
            base in "[A-Z]{3,5}",
            quote in "[a-z]{3,5}",
        ) {
            let legs = Legs::new(side, &base, &quote);
            let expected = match side {
                Side::Buy => (quote.as_str(), base.as_str()),
                Side::Sell => (base.as_str(), quote.as_str()),
            };
            prop_assert_eq!((legs.spent(), legs.acquired()), expected);
        }

        /// The base leg moves by the volume whatever the price, so only the
        /// quote's figure can be unknown.
        #[test]
        fn the_base_leg_needs_no_price(side in side(), volume in amount()) {
            let legs = Legs::new(side, "BTC", "USD");
            let on_base = match side {
                Side::Buy => legs.acquirable(volume, None),
                Side::Sell => legs.commitment(volume, None),
            };
            prop_assert_eq!(on_base, Some(volume));
        }

        /// Whichever leg the quote is, a fill moves it by the cost with the fee
        /// charged against the trader: paid on top, or taken off the proceeds.
        #[test]
        fn a_fill_charges_its_fee_on_the_quote(
            side in side(),
            volume in amount(),
            cost in amount(),
            fee in amount(),
        ) {
            let booked = Legs::new(side, "BTC", "USD").book(volume, cost, fee);
            let expected = match side {
                Side::Buy => Booking { spent: cost + fee, acquired: volume },
                Side::Sell => Booking { spent: volume, acquired: cost - fee },
            };
            prop_assert_eq!(booked, expected);
        }
    }

    /// A commitment the caller cannot size is unknown, not zero.
    #[test]
    fn an_unpriced_buy_commits_an_unknown_amount() {
        let legs = Legs::new(Side::Buy, "BTC", "USD");
        assert_eq!(legs.commitment(Decimal::ONE, None), None);
        assert_eq!(
            Legs::new(Side::Sell, "BTC", "USD").acquirable(Decimal::ONE, None),
            None
        );
    }

    /// An absurd journal figure saturates rather than panics.
    #[test]
    fn a_notional_past_the_decimal_range_saturates() {
        let legs = Legs::new(Side::Buy, "BTC", "USD");
        assert_eq!(
            legs.commitment(Decimal::MAX, Some(Decimal::TWO)),
            Some(Decimal::MAX)
        );
    }
}
