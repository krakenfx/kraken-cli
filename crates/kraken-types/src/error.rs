//! Why an amount, a client order id or a pair is refused.

/// Not in the SDK: an amount the CLI refuses to read rather than guess at.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AmountError {
    #[error("{0:?} is not an amount: write digits, optionally with a fractional part, like 0.01")]
    Malformed(String),
    #[error("{0:?} has more digits than an amount can hold exactly")]
    Unrepresentable(String),
    #[error("{0:?} is zero: use an amount above zero")]
    Zero(String),
}

/// Why a caller's client order id is refused; the SDK's messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClOrdIdError {
    #[error("Client order ID is empty.")]
    Empty,
    #[error(
        "Client order ID does not match any accepted format (UUID v4 / 32-char hex / ≤18-char \
         ASCII subset)."
    )]
    InvalidFormat,
}

/// Why a pair or an asset code is refused; the SDK's messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SymbolError {
    #[error("Symbol cannot be empty.")]
    Empty,
    #[error("Legacy X/Z prefix not accepted; use the modern form (e.g. BTC/USD, not XXBTZUSD).")]
    LegacyPrefix,
    #[error("Symbol leg or asset code must be alphanumeric; got a non-alphanumeric character.")]
    NonAlphanumeric,
    #[error("Symbol must use the modern BASE/QUOTE form with a '/' separator (e.g. BTC/USD).")]
    MissingSeparator,
    /// Not in the SDK: a spelling [`crate::VenuePair`] cannot split.
    #[error("Unknown pair '{0}'. Use slash format (e.g., BTC/USD) for uncommon pairs.")]
    UnknownPair(String),
}
