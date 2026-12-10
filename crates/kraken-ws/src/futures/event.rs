//! What a feed connection publishes, and why a feed ends.

use super::{FeedFrame, SigningFailed};
use kraken_core::error::Error;

/// An event a feed connection publishes onto its client's stream.
#[derive(Debug, Clone)]
pub enum FeedEvent {
    /// The feed subscribed: the first connect or a reconnect.
    Connected,
    /// The socket dropped; a reconnect attempt follows.
    Disconnected,
    /// A dial failed; a reconnect attempt follows.
    ConnectFailed,
    /// One data frame.
    Frame(FeedFrame),
    /// An inbound frame that was not JSON, dropped. Consumers count it: the
    /// loss is invisible to them otherwise.
    ParseFailure,
    /// The feed ended for good; nothing follows.
    Failed(FeedError),
}

/// Why a feed ended. A failure before the subscribe is on the wire ends the
/// feed at once; only a dropped dial or session is retried.
#[derive(Debug, Clone, thiserror::Error)]
pub enum FeedError {
    /// The reconnect budget ran out on a failed dial.
    #[error("Connection failed after {attempts} reconnect attempts: {last_error}")]
    DialExhausted {
        attempts: u32,
        last_error: SocketError,
    },
    /// The reconnect budget ran out on sessions that kept dropping.
    #[error("Futures WS connection lost after {attempts} reconnect attempts")]
    ConnectionLost { attempts: u32 },
    /// The venue sent an `error` event.
    #[error("Futures WS error: {0}")]
    Venue(String),
    /// A public feed's subscribe could not be sent.
    #[error("Send failed: {0}")]
    SubscribeSend(SocketError),
    #[error("Send challenge failed: {0}")]
    ChallengeSend(SocketError),
    /// A private feed's signed subscribe could not be sent.
    #[error("Send subscribe failed: {0}")]
    SignedSubscribeSend(SocketError),
    /// The venue answered the challenge request with an `error` event.
    #[error("Challenge request failed: {0}")]
    ChallengeRejected(String),
    #[error("Connection closed before challenge received")]
    ClosedBeforeChallenge,
    #[error("Stream error waiting for challenge: {0}")]
    ChallengeStream(SocketError),
    #[error("Timed out waiting for challenge response")]
    ChallengeTimeout,
    #[error(transparent)]
    Signing(SigningFailed),
}

/// A socket failure, worded as the transport reported it.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct SocketError(String);

impl From<Error> for SocketError {
    fn from(error: Error) -> Self {
        match error {
            // The socket library's own words, without the protocol layer's prefix.
            Error::Transport(reason) => Self(reason),
            other => Self(other.to_string()),
        }
    }
}
