use super::{
    trade::{DeviationUnit, OrderType, PriceField, TriggerSignal},
    types::{ClientOrderId, LeverageOutOfRange, OrderId, Perpetual, SymbolError},
};
use crate::{MoneyError, RateOutOfRange};
use kraken_core::ErrorCategory;
use kraken_types::futures::DeviationError;
use rust_decimal::Decimal;

pub type Result<T, E = FuturesError> = std::result::Result<T, E>;

/// The futures engine's failure modes. Every variant but the storage ones is
/// input or account state the engine refuses.
#[derive(Debug, thiserror::Error)]
pub enum FuturesError {
    #[error(transparent)]
    Money(#[from] MoneyError),
    #[error("fee rate {0}")]
    FeeRate(RateOutOfRange),
    #[error(transparent)]
    Leverage(#[from] LeverageOutOfRange),
    #[error(transparent)]
    Symbol(#[from] SymbolError),
    #[error("{0} is not a listed perpetual")]
    NotListed(Perpetual),
    #[error("no leverage for {symbol}: pass one on the order or set a preference")]
    LeverageUnset { symbol: Perpetual },
    #[error("{order_type} orders require a price")]
    PriceRequired { order_type: OrderType },
    #[error("{order_type} orders require a stop price")]
    StopPriceRequired { order_type: OrderType },
    #[error("{order_type} orders take no {field}")]
    PriceNotAccepted {
        field: PriceField,
        order_type: OrderType,
    },
    #[error("trailing-stop orders require a maximum deviation")]
    DeviationRequired,
    #[error(transparent)]
    Deviation(#[from] DeviationError),
    #[error("a {max_deviation} {unit} deviation leaves no positive stop price below {anchor}")]
    DeviationPastZero {
        max_deviation: Decimal,
        unit: DeviationUnit,
        anchor: Decimal,
    },
    #[error("no positive market price to fill against")]
    NoMarketPrice,
    /// The venue quoted the contract with no positive bid, ask or last.
    #[error("{0} has no positive bid, ask or last price")]
    UnpricedQuote(Perpetual),
    #[error("{symbol} has no positive {signal} trigger price")]
    UnpricedTrigger {
        symbol: Perpetual,
        signal: TriggerSignal,
    },
    #[error("post-only order would cross the spread")]
    PostOnlyWouldCross,
    #[error("reduce-only order has no opposite position to reduce")]
    NothingToReduce,
    #[error("reduce-only size {requested:.8} exceeds the position size {position:.8}")]
    ReduceExceedsPosition {
        requested: Decimal,
        position: Decimal,
    },
    #[error("insufficient margin: required {required:.2}, available {available:.2}")]
    InsufficientMargin {
        required: Decimal,
        available: Decimal,
    },
    #[error("order {0} is not open")]
    OrderNotFound(OrderId),
    #[error("no open order has client order id {0}")]
    ClientOrderNotFound(ClientOrderId),
    #[error("futures paper account is not initialized")]
    NotInitialized,
    #[error("futures paper account is already initialized")]
    AlreadyInitialized,
    /// Written by another build, or damaged.
    #[error("futures paper state is unreadable: {0}")]
    Unreadable(#[source] serde_json::Error),
    #[error("futures paper state is in format {found}, which this build cannot read")]
    UnknownFormat { found: u32 },
    /// The state file is held by another process, or reading or writing it
    /// failed.
    #[error(transparent)]
    Store(#[from] kraken_recording::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl FuturesError {
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::Money(err) => err.category(),
            Self::FeeRate(_)
            | Self::Leverage(_)
            | Self::Symbol(_)
            | Self::NotListed(_)
            | Self::LeverageUnset { .. }
            | Self::PriceRequired { .. }
            | Self::StopPriceRequired { .. }
            | Self::PriceNotAccepted { .. }
            | Self::DeviationRequired
            | Self::Deviation(_)
            | Self::DeviationPastZero { .. }
            | Self::NoMarketPrice
            | Self::PostOnlyWouldCross
            | Self::NothingToReduce
            | Self::ReduceExceedsPosition { .. }
            | Self::InsufficientMargin { .. }
            | Self::OrderNotFound(_)
            | Self::ClientOrderNotFound(_)
            | Self::NotInitialized
            | Self::AlreadyInitialized => ErrorCategory::Validation,
            Self::Unreadable(_) => ErrorCategory::Parse,
            // Venue data the engine cannot price, like any undecodable reply.
            Self::UnpricedQuote(_) | Self::UnpricedTrigger { .. } => ErrorCategory::Parse,
            // A newer build's file, like every other incompatible version.
            Self::UnknownFormat { .. } => ErrorCategory::Config,
            Self::Store(err) => err.category(),
            Self::Io(_) => ErrorCategory::Io,
        }
    }
}

/// A market-priced call's failure: the engine refused, or the feed failed.
pub type Error<E> = crate::Error<FuturesError, E>;
