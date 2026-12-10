use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// The venue's highest leverage on a perpetual.
const MAX_LEVERAGE: Decimal = dec!(200);

/// Position notional over margin, in `[1, MAX_LEVERAGE]`; fractional allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Leverage(Decimal);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("leverage must be between 1 and {MAX_LEVERAGE}, got {0}")]
pub struct LeverageOutOfRange(pub Decimal);

impl Leverage {
    pub const fn get(self) -> Decimal {
        self.0
    }
}

impl TryFrom<Decimal> for Leverage {
    type Error = LeverageOutOfRange;

    fn try_from(value: Decimal) -> Result<Self, Self::Error> {
        if (Decimal::ONE..=MAX_LEVERAGE).contains(&value) {
            Ok(Self(value))
        } else {
            Err(LeverageOutOfRange(value))
        }
    }
}

impl From<Leverage> for Decimal {
    fn from(leverage: Leverage) -> Self {
        leverage.0
    }
}

/// Delegates, so a caller's `{:.1}` precision reaches the decimal.
impl fmt::Display for Leverage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Serialize for Leverage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        rust_decimal::serde::str::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for Leverage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = rust_decimal::serde::str::deserialize(deserializer)?;
        Self::try_from(value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bounds_are_leverage_and_just_past_them_is_not() {
        for inside in [Decimal::ONE, dec!(2.5), MAX_LEVERAGE] {
            assert!(Leverage::try_from(inside).is_ok(), "{inside}");
        }
        for outside in [dec!(0.99), MAX_LEVERAGE + dec!(0.01)] {
            assert_eq!(
                Leverage::try_from(outside),
                Err(LeverageOutOfRange(outside))
            );
        }
    }

    #[test]
    fn display_keeps_the_callers_precision() {
        let ten = Leverage::try_from(dec!(10)).unwrap();
        assert_eq!(format!("{ten:.1}x"), "10.0x");
    }
}
