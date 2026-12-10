//! What the streaming runtime reads from each protocol's events: Spot v2's
//! [`Event`] and the Futures v1 [`FeedEvent`] run through the same fan-out,
//! sink driver and shutdown.

use super::abort_error;
use crate::{
    errors::KrakenError,
    venue::{AbortCause, Event, FeedEvent, FeedFrame},
};
use kraken_core::{ChannelMessage, Correlated, SubscribeAck, endpoint::Endpoint};

/// A protocol's stream events, as the runtime consumes them.
pub(crate) trait StreamEvent: Clone + Send + 'static {
    /// A data frame, as a sink records it.
    type Frame: Send + 'static;
    /// Where a connection lives: a second connect there is a reconnect.
    type Socket: Copy + PartialEq + Send + 'static;

    /// The data frame this event carries, or the event back.
    fn into_frame(self) -> Result<Self::Frame, Self>;

    /// What this event tells the runtime besides data.
    fn signal(&self) -> Signal<Self::Socket>;

    /// The subscription this event acknowledges, when it is a granted one.
    fn into_acknowledged(self) -> Option<Correlated<SubscribeAck>> {
        None
    }

    /// Log a non-data event, once, at the level it deserves.
    fn log(&self);
}

pub(crate) enum Signal<S> {
    /// The stream is live; readiness fires on the first.
    Ready,
    Connected(S),
    /// An inbound frame failed to parse and was dropped: a hole in the capture.
    Unparsed,
    /// The session fails. `ends_stream` stops it at once; otherwise the stream
    /// degrades and the error surfaces once it ends.
    Failed {
        error: KrakenError,
        ends_stream: bool,
    },
    Other,
}

impl StreamEvent for Event {
    type Frame = ChannelMessage;
    type Socket = Endpoint;

    fn into_frame(self) -> Result<ChannelMessage, Self> {
        match self {
            Self::Message(frame) => Ok(frame),
            other @ (Self::Connected(_)
            | Self::Disconnected(_)
            | Self::ConnectFailed(_)
            | Self::Ack(_)
            | Self::ApiError(_)
            | Self::Heartbeat
            | Self::ParseFailure(_)
            | Self::Aborted { .. }) => Err(other),
        }
    }

    fn signal(&self) -> Signal<Endpoint> {
        match self {
            Self::Ack(_) => Signal::Ready,
            Self::Connected(endpoint) => Signal::Connected(*endpoint),
            Self::ParseFailure(_) => Signal::Unparsed,
            Self::Aborted { endpoint, cause } => Signal::Failed {
                error: abort_error(*endpoint, cause),
                // A spent budget can be an outage rather than a dead end: end the
                // whole stream so a supervisor sees the error, instead of streaming
                // on with one endpoint gone for good.
                ends_stream: matches!(cause, AbortCause::RetriesExhausted { .. }),
            },
            Self::Message(_)
            | Self::Disconnected(_)
            | Self::ConnectFailed(_)
            | Self::ApiError(_)
            | Self::Heartbeat => Signal::Other,
        }
    }

    fn into_acknowledged(self) -> Option<Correlated<SubscribeAck>> {
        let Self::Ack(resp) = self else {
            return None;
        };
        resp.into_acknowledged()
    }

    /// A failed ack and lifecycle go to stderr; a successful ack is silent
    /// unless it carries warnings.
    fn log(&self) {
        match self {
            Self::Message(_) => {}
            Self::Ack(resp) => {
                if let Some(warnings) = resp
                    .acknowledgement()
                    .and_then(|ack| ack.warnings.as_ref())
                    .filter(|w| !w.is_empty())
                {
                    let joined = warnings.join("; ");
                    tracing::warn!(method = %resp.method(), warnings = %joined, "ack warning");
                }
            }
            Self::ApiError(resp) => {
                let error = resp.error.as_deref().unwrap_or("unknown error");
                tracing::warn!(method = %resp.method(), %error, "api error");
            }
            Self::Connected(endpoint) => {
                tracing::debug!(%endpoint, "socket connected");
            }
            Self::Disconnected(endpoint) => {
                tracing::debug!(%endpoint, "socket disconnected");
            }
            // The connection actor already warned and the monitor counts it.
            Self::ConnectFailed(endpoint) => {
                tracing::debug!(%endpoint, "socket connect attempt failed");
            }
            // Keepalive: liveness for the monitor, nothing to record or render here.
            Self::Heartbeat => {}
            // The connection actor already warned with the parse error; the count
            // lands in the capture summary.
            Self::ParseFailure(endpoint) => {
                tracing::debug!(%endpoint, "unparseable frame dropped");
            }
            // The actor already warned with the cause; the pump fails the session.
            Self::Aborted { endpoint, .. } => {
                tracing::debug!(%endpoint, "connection aborted; endpoint is done for this session");
            }
        }
    }
}

/// A futures feed has one socket, so its socket carries no name.
impl StreamEvent for FeedEvent {
    type Frame = FeedFrame;
    type Socket = ();

    fn into_frame(self) -> Result<FeedFrame, Self> {
        match self {
            Self::Frame(frame) => Ok(frame),
            other @ (Self::Connected
            | Self::Disconnected
            | Self::ConnectFailed
            | Self::ParseFailure
            | Self::Failed(_)) => Err(other),
        }
    }

    fn signal(&self) -> Signal<()> {
        match self {
            Self::Connected => Signal::Connected(()),
            Self::ParseFailure => Signal::Unparsed,
            Self::Failed(error) => Signal::Failed {
                error: error.clone().into(),
                ends_stream: true,
            },
            Self::Frame(_) | Self::Disconnected | Self::ConnectFailed => Signal::Other,
        }
    }

    /// The connection actor already logged each at its level.
    fn log(&self) {
        match self {
            Self::Frame(_) => {}
            Self::Connected => tracing::debug!("feed subscribed"),
            Self::Disconnected => tracing::debug!("feed socket disconnected"),
            Self::ConnectFailed => tracing::debug!("feed connect attempt failed"),
            Self::ParseFailure => tracing::debug!("unparseable feed frame dropped"),
            Self::Failed(error) => tracing::debug!(%error, "feed ended"),
        }
    }
}
