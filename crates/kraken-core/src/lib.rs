//! Typed wire model and error taxonomy for the Kraken Spot WebSocket v2
//! protocol.
//!
//! Source: <https://docs.kraken.com/api/docs/websocket-v2>. Split into the outgoing
//! `request` methods and their `wire` framing, the incoming `response` reply
//! model and `inbound` frame classification, the [`subscribe`] channel
//! catalogue and payloads, the [`endpoint`] socket catalogue, the [`error`]
//! type, and the `primitives` shared by all of them. [`ErrorCategory`] and the
//! [`VenueCode`] vocabulary live here because every crate can depend on this
//! layer.
//!
//! Layer 0 by construction: pure data — parsing, validation, serialization —
//! with no I/O, no async runtime, and no transport dependencies.
//!
//! The root re-exports below are the public surface; only the modules external
//! code actually paths into stay `pub`.

#![warn(missing_debug_implementations)]
// Tests assert with unwrap/panic by design; the workspace lints deny them elsewhere.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::panic))]

mod category;
pub mod endpoint;
pub mod error;
mod inbound;
pub mod name;
mod primitives;
mod rejection;
mod request;
mod response;
mod spot_rejection;
pub mod subscribe;
mod venue_code;
mod wire;

pub use category::ErrorCategory;
pub use endpoint::Endpoint;
pub use error::Error;
pub use inbound::Inbound;
pub use primitives::{OrderSide, OrderType, PairVenue};
pub use rejection::{MarginShortfall, PairLimits, Rejection};
pub use request::{
    AddOrderParams, AddOrderResult, AmendOrderParams, AmendOrderResult, BatchAddParams,
    BatchCancelParams, BatchOrderParams, CancelAllOrdersAfterParams, CancelAllOrdersAfterResult,
    CancelAllParams, CancelOrderParams, CancelOrderResult, ConditionalClose, CountResult,
    FeePreference, OrderUserref, OrderUserrefError, PingParams, Pong, PriceType, StpType,
    TimeInForce, TriggerReference, Triggers,
};
pub use response::{Correlated, Correlation, Method, MethodReply, MethodResponse, SubscribeAck};
pub use spot_rejection::{RequestEffect, SpotRejection};
pub use subscribe::{
    BookDepth, Channel, ChannelData, ChannelMessage, EventTrigger, Level3Depth, OhlcInterval,
    SubscribableChannel, Users, WsSubscription,
};
pub use venue_code::VenueCode;
pub use wire::{MAY_HAVE_EXECUTED, Request, Wire};
