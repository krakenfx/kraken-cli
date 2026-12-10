use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// The change from a starting value: in money, and as a percentage of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pnl {
    pub amount: Decimal,
    /// Zero when the start is not positive: there is nothing to divide by.
    pub pct: Decimal,
}

impl Pnl {
    pub fn between(start: Decimal, value: Decimal) -> Self {
        let amount = value - start;
        let pct = if start > Decimal::ZERO {
            amount / start * dec!(100)
        } else {
            Decimal::ZERO
        };
        Self { amount, pct }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfunded_start_reports_no_percentage() {
        assert_eq!(
            Pnl::between(Decimal::ZERO, dec!(5)),
            Pnl {
                amount: dec!(5),
                pct: Decimal::ZERO
            }
        );
        assert_eq!(Pnl::between(dec!(200), dec!(150)).pct, dec!(-25));
    }
}
