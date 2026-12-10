//! Kraken WebSocket transport: Spot v2 over [`kraken_core`]'s wire model, and
//! the Futures v1 [`futures`] feeds. [`StreamClient`] reconnects per endpoint;
//! [`RequestClient`] uses single-use sockets.

#![warn(missing_debug_implementations)]

//! [`Event`] is exhaustive and configuration fields are public while this crate
//! remains workspace-private.

// Tests assert with unwrap/panic by design; the workspace lints deny them elsewhere.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::panic))]

mod backoff;
mod config;
mod connection;
#[cfg(test)]
mod connection_tests;
pub mod futures;
#[cfg(test)]
mod mock_transport;
mod request_client;
mod stream_client;
mod token;
mod transport;

pub use backoff::ReconnectPolicy;
pub use config::{Urls, WsConfig};
pub use connection::{AbortCause, Event};
pub use request_client::{ReplyBatch, RequestClient};
pub use stream_client::{EventStream, StreamClient};
pub use token::{BoxFuture, Minted, TokenSource};
