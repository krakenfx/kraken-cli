//! Why a trade request, or the input it is read from, is refused.

use crate::AmountError;
use kraken_core::Rejection;

/// A request refused before it is sent. The variants carried over keep the
/// SDK's names and messages, without its transport-only fields.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TradeError {
    /// A rule this crate checks before send, named in `detail`.
    #[error("Invalid order: {detail}.")]
    InvalidOrder { detail: String },
    #[error("Both `userref` and `cl_ord_id` set; pick one.")]
    ConflictingOrderIdentifiers,
    /// Not in the SDK: Kraken answers a missing `+` with only "Invalid price".
    #[error(
        "A trailing offset is a distance from the market price, not a stop price. Write it with \
         +, for example +5% or +500, on buy and on sell. The order side sets the direction."
    )]
    TrailingOffsetSign,
    #[error("`settle-position` requires leverage >= 1.")]
    SettlePositionRequiresLeverage,
    #[error("`reduce_only` requires a margin order or leverage > 1.")]
    ReduceOnlyRequiresLeverage,
    #[error("Batch size out of range; require {min}-{max} orders.")]
    BatchSizeOutOfRange { min: u32, max: u32 },
    /// Not in the SDK.
    #[error(
        "Kraken cancels {min} to {max} distinct ids per batch; got {count}. Cancel a single order \
         on its own, or split a longer list."
    )]
    CancelBatchSizeOutOfRange {
        count: usize,
        min: usize,
        max: usize,
    },
    /// Not in the SDK: a CLI cancel names its orders as a list.
    #[error("Cancel request names no order.")]
    EmptyCancelRequest,
}

impl TradeError {
    /// The stable code of a refusal an agent can route on.
    #[must_use]
    pub const fn rejection(&self) -> Option<Rejection> {
        match self {
            Self::TrailingOffsetSign => Some(Rejection::TrailingOffsetSign),
            Self::InvalidOrder { .. }
            | Self::ConflictingOrderIdentifiers
            | Self::SettlePositionRequiresLeverage
            | Self::ReduceOnlyRequiresLeverage
            | Self::BatchSizeOutOfRange { .. }
            | Self::CancelBatchSizeOutOfRange { .. }
            | Self::EmptyCancelRequest => None,
        }
    }

    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        Self::InvalidOrder {
            detail: detail.into(),
        }
    }
}

/// Not in the SDK: a price the CLI refuses to read rather than guess at.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PriceError {
    #[error(transparent)]
    Amount(#[from] AmountError),
    #[error("{0:?}: `#` leaves the direction to Kraken; write + or - instead")]
    EitherDirection(String),
    #[error("{0:?}: a relative price of zero is no offset; give an absolute price")]
    ZeroOffset(String),
    #[error("{0:?}: a percentage is relative, so it needs + or - in front")]
    UnsignedPercent(String),
}

/// Not in the SDK: a wire token that names no variant.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a known value")]
pub struct UnknownToken(pub String);
