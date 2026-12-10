//! A fee or slippage rate: a fraction of the traded notional.

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// A fraction in `[0, 1]`. Serialized as an exact decimal string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rate(Decimal);

/// A rate outside `[0, 1]`. Callers prefix what the rate is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("must be between 0 and 1, got {0}")]
pub struct RateOutOfRange(pub Decimal);

impl Rate {
    pub const ZERO: Self = Self(Decimal::ZERO);

    /// For constants already known to lie in `[0, 1]`.
    pub(crate) const fn from_const(value: Decimal) -> Self {
        Self(value)
    }

    pub const fn get(self) -> Decimal {
        self.0
    }

    /// What this rate charges on `notional`: the one fee formula both engines
    /// book.
    pub fn fee_on(self, notional: Decimal) -> Decimal {
        notional * self.0
    }

    pub fn percent(self) -> Decimal {
        self.0 * Decimal::ONE_HUNDRED
    }
}

impl TryFrom<Decimal> for Rate {
    type Error = RateOutOfRange;

    fn try_from(value: Decimal) -> Result<Self, Self::Error> {
        if (Decimal::ZERO..=Decimal::ONE).contains(&value) {
            Ok(Self(value))
        } else {
            Err(RateOutOfRange(value))
        }
    }
}

impl From<Rate> for Decimal {
    fn from(rate: Rate) -> Self {
        rate.0
    }
}

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Serialize for Rate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        rust_decimal::serde::str::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for Rate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = rust_decimal::serde::str::deserialize(deserializer)?;
        Self::try_from(value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn both_bounds_are_rates_and_just_past_them_is_not() {
        for inside in [Decimal::ZERO, Decimal::ONE] {
            assert!(Rate::try_from(inside).is_ok(), "{inside}");
        }
        for outside in [dec!(-0.0001), dec!(1.0001)] {
            assert_eq!(Rate::try_from(outside), Err(RateOutOfRange(outside)));
        }
    }

    #[test]
    fn a_stored_rate_outside_the_range_does_not_load() {
        assert!(serde_json::from_str::<Rate>(r#""1.5""#).is_err());
        assert_eq!(
            serde_json::from_str::<Rate>(r#""0.0005""#).unwrap(),
            Rate::try_from(dec!(0.0005)).unwrap()
        );
    }
}
