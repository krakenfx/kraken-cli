//! Fee rates as Kraken quotes them.

use rust_decimal::Decimal;
use serde::Serialize;

/// A fee in percent of the traded notional (`0.2000` is 0.20%). A negative
/// maker rate is a rebate. Publishes as an exact decimal string: a JSON float
/// would round it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct FeeRate(
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    Decimal,
);

impl FeeRate {
    /// Keeps Kraken's scale, so `0.2000` stays `0.2000` in the output.
    #[must_use]
    pub const fn from_percent(percent: Decimal) -> Self {
        Self(percent)
    }

    #[must_use]
    pub const fn percent(self) -> Decimal {
        self.0
    }

    /// The unrounded fee on `amount`, in `amount`'s currency; `None` past
    /// `Decimal`'s range.
    #[must_use]
    pub fn fee_on(self, amount: Decimal) -> Option<Decimal> {
        Some(amount.checked_mul(self.0)? / Decimal::ONE_HUNDRED)
    }
}

/// A pair's maker and taker rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeeSchedule {
    #[serde(rename = "maker_pct")]
    maker: FeeRate,
    #[serde(rename = "taker_pct")]
    taker: FeeRate,
}

impl FeeSchedule {
    #[must_use]
    pub const fn new(maker: FeeRate, taker: FeeRate) -> Self {
        Self { maker, taker }
    }

    /// Kraken quotes a pair that is not on a maker/taker schedule with one
    /// rate, the taker one, and no maker rate.
    #[must_use]
    pub fn from_quoted(taker: FeeRate, maker: Option<FeeRate>) -> Self {
        Self::new(maker.unwrap_or(taker), taker)
    }

    #[must_use]
    pub const fn maker(&self) -> FeeRate {
        self.maker
    }

    #[must_use]
    pub const fn taker(&self) -> FeeRate {
        self.taker
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn a_pair_quoted_with_one_rate_pays_it_as_maker_too() {
        let one = FeeRate::from_percent(dec!(0.2000));
        assert_eq!(FeeSchedule::from_quoted(one, None).maker(), one);
    }

    #[test]
    fn a_rate_publishes_as_an_exact_string_with_kraken_scale() {
        let rebate = FeeRate::from_percent(dec!(-0.0200));
        assert_eq!(serde_json::to_value(rebate).unwrap(), "-0.0200");
    }
}
