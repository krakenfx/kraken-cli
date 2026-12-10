use crate::{MoneyError, OrderId};
use kraken_core::ErrorCategory;
use kraken_types::SymbolError;
use rust_decimal::Decimal;

pub type Result<T, E = SpotError> = std::result::Result<T, E>;

/// A spot verb's failure: the engine refused, or the quotes port failed.
pub type Error<E> = crate::Error<SpotError, E>;

/// Why the spot engine refused. Each message is a pinned agent-retry text,
/// verbatim from 0.5: the lab and workspace print it without the binary's
/// bridge, so the recovery hint lives here.
#[derive(Debug, thiserror::Error)]
pub enum SpotError {
    #[error(transparent)]
    Money(#[from] MoneyError),
    #[error(transparent)]
    Symbol(#[from] SymbolError),
    /// A market buy short of its quote currency; cash reads to the cent.
    #[error("Insufficient {currency} balance. Available: {available:.2}, Required: {required:.2}")]
    CashShort {
        currency: String,
        available: Decimal,
        required: Decimal,
    },
    #[error("Insufficient {asset} balance. Available: {available:.8}, Required: {required:.8}")]
    BalanceShort {
        asset: String,
        available: Decimal,
        required: Decimal,
    },
    #[error("Order {id} not found in open orders")]
    OrderNotFound { id: OrderId },
    #[error(
        "Paper account not initialized. Create a workspace: 'kraken paper init <name> --capital \
         <amount> --fee-rate <rate>'."
    )]
    NotInitialized,
    #[error("Paper simulation requires an account funded with explicit fee rates.")]
    MissingSimulationFees,
    #[error("Paper account already initialized. Use 'kraken paper reset' to start over.")]
    AlreadyInitialized,
    /// A journal record from a newer build: folding past it would corrupt
    /// balances.
    #[error(
        "account log record version {found} is newer than this build supports ({supported}); \
         upgrade kraken"
    )]
    NewerJournal { found: u32, supported: u32 },
    /// The journal store failed, the busy-lock refusal included.
    #[error(transparent)]
    Journal(#[from] kraken_recording::Error),
}

impl SpotError {
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::Money(err) => err.category(),
            Self::Symbol(_)
            | Self::CashShort { .. }
            | Self::BalanceShort { .. }
            | Self::OrderNotFound { .. }
            | Self::NotInitialized
            | Self::MissingSimulationFees
            | Self::AlreadyInitialized => ErrorCategory::Validation,
            Self::NewerJournal { .. } => ErrorCategory::Config,
            Self::Journal(err) => err.category(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hosts other than the binary print these unbridged, so the 0.5 texts,
    /// recovery hints included, are the engine's own.
    #[test]
    fn the_account_state_refusals_keep_their_0_5_texts() {
        let cases = [
            (
                SpotError::NotInitialized,
                "Paper account not initialized. Create a workspace: 'kraken paper init <name> \
                 --capital <amount> --fee-rate <rate>'.",
            ),
            (
                SpotError::AlreadyInitialized,
                "Paper account already initialized. Use 'kraken paper reset' to start over.",
            ),
            (
                SpotError::NewerJournal {
                    found: 2,
                    supported: 1,
                },
                "account log record version 2 is newer than this build supports (1); upgrade \
                 kraken",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }

    /// The texts an agent retries on, nested refusals included.
    #[test]
    fn the_input_and_balance_refusals_keep_their_texts() {
        let cases = [
            (
                SpotError::from(
                    crate::validate_money(Decimal::ZERO, "Volume").expect_err("zero is not money"),
                ),
                "Volume must be a positive number",
            ),
            (
                SpotError::Symbol(SymbolError::UnknownPair("NOPEUSD".into())),
                "Unknown pair 'NOPEUSD'. Use slash format (e.g., BTC/USD) for uncommon pairs.",
            ),
            (
                SpotError::BalanceShort {
                    asset: "BTC".into(),
                    available: Decimal::new(5, 3),
                    required: Decimal::new(5, 0),
                },
                "Insufficient BTC balance. Available: 0.00500000, Required: 5.00000000",
            ),
            (
                SpotError::CashShort {
                    currency: "USD".into(),
                    available: Decimal::new(5, 0),
                    required: Decimal::new(1005, 2),
                },
                "Insufficient USD balance. Available: 5.00, Required: 10.05",
            ),
            (
                SpotError::OrderNotFound {
                    id: "PAPER-99999".into(),
                },
                "Order PAPER-99999 not found in open orders",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
        assert_eq!(
            crate::spot::UnknownOrderType("stop".into()).to_string(),
            "Invalid order type 'stop'. Must be 'market' or 'limit'."
        );
    }
}
