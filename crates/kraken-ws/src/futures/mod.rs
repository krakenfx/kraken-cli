//! Kraken Futures WebSocket v1 (challenge-signed private feeds, client ping)
//! over the Spot stream's transport and backoff. The application signs each
//! challenge through [`ChallengeSigner`], so this crate never holds a secret.

mod challenge;
mod client;
mod connection;
mod event;
mod frame;
#[cfg(test)]
mod tests;

use crate::ReconnectPolicy;
pub use challenge::{ChallengeSigner, SigningFailed};
pub use client::{FeedClient, FeedConfig, FeedEvents, Subscription};
pub use event::{FeedError, FeedEvent, SocketError};
pub use frame::{FeedFrame, FeedName};
use std::time::Duration;

/// The production Futures WS v1 endpoint.
pub const DEFAULT_URL: &str = "wss://futures.kraken.com/ws/v1";

pub const RECONNECT_POLICY: ReconnectPolicy = ReconnectPolicy {
    initial: Duration::from_secs(1),
    max: Duration::from_secs(30),
    jitter_max: Duration::from_millis(750),
    stable_after: Duration::from_secs(30),
    max_attempts: 12,
};
