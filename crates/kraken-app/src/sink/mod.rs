//! CLI-side sink plumbing over [`kraken_recording`]: [`driver`] feeds sinks
//! from the stream, [`fanout`] tees durable backends to a best-effort stdout,
//! and [`stdout`] renders frames per `-o`.

pub(crate) mod driver;
pub(crate) mod fanout;
pub(crate) mod stdout;

use kraken_core::{Correlated, SubscribeAck, endpoint::Endpoint};
use kraken_recording::{CaptureSink, RecordingIntegrity, Result, Sink};
pub(crate) use stdout::{AckEcho, print_correlated, print_result};

/// What the stream [`driver`] asks of a sink beyond its frames: a marker per
/// reconnect, each granted subscription, and the session's integrity summary
/// at the end.
pub(crate) trait StreamSink: Sink {
    /// Where a connection lives, as the stream's events name it.
    type Socket;

    fn record_reconnect(&mut self, socket: Self::Socket) -> Result<()>;

    /// Default no-op: a capture keeps frames, not replies.
    fn record_ack(&mut self, _ack: &Correlated<SubscribeAck>) -> Result<()> {
        Ok(())
    }

    fn finalize(self, summary: RecordingIntegrity) -> Result<()>
    where
        Self: Sized;
}

/// Every market-capture sink streams Spot frames, keyed by endpoint.
impl<S: CaptureSink> StreamSink for S {
    type Socket = Endpoint;

    fn record_reconnect(&mut self, endpoint: Endpoint) -> Result<()> {
        CaptureSink::record_reconnect(self, endpoint)
    }

    fn finalize(self, summary: RecordingIntegrity) -> Result<()> {
        CaptureSink::finalize(self, summary)
    }
}
