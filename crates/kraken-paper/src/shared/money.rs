//! The money guard both paper engines share.

use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// Caps operands so `Decimal` multiplication cannot overflow mid-command.
pub(crate) const MAX_MONEY: Decimal = dec!(1_000_000_000_000);

/// A user-supplied money value outside `(0, MAX_MONEY]`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoneyError {
    #[error("{what} must be a positive number")]
    NotPositive { what: String },
    #[error("{what} must be at most {MAX_MONEY}")]
    AboveCap { what: String },
}

impl MoneyError {
    pub fn category(&self) -> kraken_core::ErrorCategory {
        match self {
            Self::NotPositive { .. } | Self::AboveCap { .. } => {
                kraken_core::ErrorCategory::Validation
            }
        }
    }
}

/// The one gate that keeps engine arithmetic panic-free (see `MAX_MONEY`).
pub fn validate_money(value: Decimal, what: &str) -> Result<(), MoneyError> {
    if value <= Decimal::ZERO {
        return Err(MoneyError::NotPositive { what: what.into() });
    }
    if value > MAX_MONEY {
        return Err(MoneyError::AboveCap { what: what.into() });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cap_itself_is_accepted_and_one_unit_more_is_not() {
        assert_eq!(validate_money(MAX_MONEY, "size"), Ok(()));
        assert_eq!(
            validate_money(MAX_MONEY + Decimal::ONE, "size"),
            Err(MoneyError::AboveCap {
                what: "size".into()
            })
        );
    }

    #[test]
    fn zero_is_refused_as_not_positive() {
        assert_eq!(
            validate_money(Decimal::ZERO, "price").map_err(|e| e.to_string()),
            Err("price must be a positive number".into())
        );
    }
}
