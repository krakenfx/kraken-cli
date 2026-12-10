use crate::{Rate, futures::Result, validate_money};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// The collateral an account opens with when the caller names none.
const DEFAULT_COLLATERAL: Decimal = dec!(10_000);
const DEFAULT_CURRENCY: &str = "USD";

/// What a futures paper account is opened with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountTerms {
    collateral: Decimal,
    currency: String,
    fee_rate: Rate,
}

impl AccountTerms {
    pub fn new(collateral: Decimal, currency: impl Into<String>, fee_rate: Rate) -> Result<Self> {
        validate_money(collateral, "starting collateral")?;
        Ok(Self {
            collateral,
            currency: currency.into().to_uppercase(),
            fee_rate,
        })
    }

    /// Opens with the usual collateral and currency at the caller's chosen fee.
    pub fn with_fee_rate(fee_rate: Rate) -> Self {
        Self {
            collateral: DEFAULT_COLLATERAL,
            currency: DEFAULT_CURRENCY.into(),
            fee_rate,
        }
    }

    pub fn collateral(&self) -> Decimal {
        self.collateral
    }

    pub fn currency(&self) -> &str {
        &self.currency
    }

    pub fn fee_rate(&self) -> Rate {
        self.fee_rate
    }
}

/// A reset's changes; `None` keeps the term it is applied to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermsUpdate {
    pub collateral: Option<Decimal>,
    pub currency: Option<String>,
    pub fee_rate: Option<Rate>,
}

impl TermsUpdate {
    pub(crate) fn apply_to(self, base: AccountTerms) -> Result<AccountTerms> {
        self.apply_to_parts(base.collateral, base.currency, base.fee_rate)
    }

    /// Only the result is checked, so a stored term now out of range never
    /// blocks the reset that replaces it.
    pub(crate) fn apply_to_parts(
        self,
        collateral: Decimal,
        currency: String,
        fee_rate: Rate,
    ) -> Result<AccountTerms> {
        AccountTerms::new(
            self.collateral.unwrap_or(collateral),
            self.currency.unwrap_or(currency),
            self.fee_rate.unwrap_or(fee_rate),
        )
    }
}
