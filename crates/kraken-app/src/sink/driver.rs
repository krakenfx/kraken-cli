//! Feeds a stream's broadcast into a synchronous sink on a blocking thread.
//! Kept outside [`Sink`](kraken_recording::Sink): the trait knows entries, not
//! the [`StreamEvent`] lifecycle around them.

use crate::{
    errors::{KrakenError, Result},
    sink::StreamSink,
    stream::{Lifecycle, StreamEvent},
};
use chrono::Utc;
use kraken_recording::RecordingIntegrity;
use tokio::{sync::broadcast, task::JoinHandle};

/// Data frames coalesced into one [`kraken_recording::Sink::record`] call — one
/// stdout flush, one DB transaction. A quiet feed still yields a one-frame
/// batch immediately.
const SINK_BATCH_SIZE: usize = 256;

/// The handle resolves to the first sink error, else the
/// [`finalize`](StreamSink::finalize) result.
pub(crate) fn run<E, S>(mut sink: S, mut events: broadcast::Receiver<E>) -> JoinHandle<Result<()>>
where
    E: StreamEvent,
    S: StreamSink<Item = E::Frame, Socket = E::Socket> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let mut fatal: Option<KrakenError> = None;
        // Stamped into the tape at finalize, so loss and resets are observable.
        let mut stats = CaptureStats::default();
        // Reused across batches: `record` only borrows it, so one allocation
        // serves the whole session.
        let mut batch = Vec::with_capacity(SINK_BATCH_SIZE);
        loop {
            let event = match events.blocking_recv() {
                Ok(event) => event.into_frame(),
                Err(broadcast::error::RecvError::Lagged(dropped)) => {
                    warn_lagged(dropped);
                    stats.note_lag(dropped);
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            };
            match event {
                Ok(data) => {
                    // Coalesce this and any already-queued data into one record
                    // call; a non-data event pulled mid-coalesce is held and
                    // routed after the record so its wire order is preserved.
                    batch.clear();
                    batch.push(data);
                    let mut deferred = None;
                    while batch.len() < SINK_BATCH_SIZE {
                        match events.try_recv().map(E::into_frame) {
                            Ok(Ok(more)) => batch.push(more),
                            // Hold a non-data event and stop coalescing.
                            Ok(Err(other)) => {
                                deferred = Some(other);
                                break;
                            }
                            // Nothing buffered right now — flush what we have.
                            Err(broadcast::error::TryRecvError::Empty) => break,
                            // All senders gone — flush; the outer
                            // blocking_recv() then drains to Closed and finalizes.
                            Err(broadcast::error::TryRecvError::Closed) => break,
                            // The ring overwrote frames while we coalesced;
                            // warn, then flush. tokio has reset our cursor to
                            // the oldest retained value, so the next
                            // blocking_recv() resumes with no extra loss.
                            Err(broadcast::error::TryRecvError::Lagged(dropped)) => {
                                warn_lagged(dropped);
                                stats.note_lag(dropped);
                                break;
                            }
                        }
                    }
                    if let Err(e) = sink.record(&batch) {
                        // Route the held event first so a pending diagnostic
                        // is not lost on the error path. The record failure
                        // stays the fatal error; a failure routing the held event
                        // on top of it is shadowed but must not vanish silently.
                        if let Some(event) = deferred
                            && let Err(error) = route_and_tally(event, &mut stats, &mut sink)
                        {
                            tracing::warn!(%error, "held event also failed after a record error");
                        }
                        fatal = Some(e.into());
                        break;
                    }
                    if let Some(event) = deferred
                        && let Err(e) = route_and_tally(event, &mut stats, &mut sink)
                    {
                        fatal = Some(e.into());
                        break;
                    }
                }
                Err(other) => {
                    if let Err(e) = route_and_tally(other, &mut stats, &mut sink) {
                        fatal = Some(e.into());
                        break;
                    }
                }
            }
        }
        let finalized = sink.finalize(stats.summary()).map_err(KrakenError::from);
        match fatal {
            // The record failure is the error the caller acts on; a finalize failure
            // on top of it is shadowed but must not vanish silently.
            Some(fatal) => {
                if let Err(error) = finalized {
                    tracing::warn!(%error, "sink finalize also failed after a record error");
                }
                Err(fatal)
            }
            None => finalized,
        }
    })
}

/// Warn that the broadcast dropped frames this receiver never read. Shared by
/// both receive paths so the two diagnostics can't drift.
fn warn_lagged(dropped: u64) {
    tracing::warn!(dropped, "event stream lagged");
}

/// Per-session capture statistics tallied by [`run`] and stamped into the
/// tape at finalize.
struct CaptureStats<S> {
    /// Frames the broadcast ring overwrote before this recorder read them.
    events_dropped: u64,
    lifecycle: Lifecycle<S>,
}

// Hand-written: a derive would demand `S: Default`, which no socket needs.
impl<S> Default for CaptureStats<S> {
    fn default() -> Self {
        Self {
            events_dropped: 0,
            lifecycle: Lifecycle::default(),
        }
    }
}

impl<S: Copy + PartialEq> CaptureStats<S> {
    /// Account for `dropped` frames the broadcast ring discarded (saturating).
    fn note_lag(&mut self, dropped: u64) {
        self.events_dropped = self.events_dropped.saturating_add(dropped);
    }

    /// The end-of-session summary, stamped at the current instant.
    fn summary(&self) -> RecordingIntegrity {
        RecordingIntegrity {
            window_end: Utc::now(),
            events_dropped: self.events_dropped,
            frames_unparsed: self.lifecycle.frames_unparsed(),
            reconnect_count: self.lifecycle.reconnects(),
        }
    }
}

/// Every non-data path counts, logs and announces a reconnect through here. A
/// marker failure is fatal like a record error.
fn route_and_tally<E, S>(
    event: E,
    stats: &mut CaptureStats<E::Socket>,
    sink: &mut S,
) -> kraken_recording::Result<()>
where
    E: StreamEvent,
    S: StreamSink<Socket = E::Socket>,
{
    let reconnected = stats.lifecycle.observe(&event.signal());
    event.log();
    if let Some(socket) = reconnected {
        sink.record_reconnect(socket)?;
    }
    match event.into_acknowledged() {
        Some(ack) => sink.record_ack(&ack),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::venue::Event;
    use kraken_core::{ChannelMessage, endpoint::Endpoint};
    use kraken_recording::{CaptureSink, Sink};
    use std::sync::{Arc, Mutex};

    /// Keeps the integrity summary [`run`] stamps at finalize.
    struct SummaryProbe(Arc<Mutex<Option<RecordingIntegrity>>>);

    impl Sink for SummaryProbe {
        type Item = ChannelMessage;

        fn record(&mut self, _batch: &[ChannelMessage]) -> kraken_recording::Result<()> {
            Ok(())
        }
    }

    impl CaptureSink for SummaryProbe {
        fn finalize(self, summary: RecordingIntegrity) -> kraken_recording::Result<()> {
            *self.0.lock().unwrap() = Some(summary);
            Ok(())
        }
    }

    #[tokio::test]
    async fn parse_failures_are_counted_into_the_summary() {
        let summary = Arc::new(Mutex::new(None));
        let sink = SummaryProbe(Arc::clone(&summary));
        let (tx, rx) = broadcast::channel(2);
        tx.send(Event::ParseFailure(Endpoint::Public)).unwrap();
        tx.send(Event::ParseFailure(Endpoint::Auth)).unwrap();
        drop(tx);
        run(sink, rx).await.unwrap().unwrap();

        let summary = summary
            .lock()
            .unwrap()
            .take()
            .expect("finalize stamps a summary");
        assert_eq!(summary.frames_unparsed, 2);
    }

    /// A `Send` sink that logs every reconnect marker it receives, so run-level
    /// tests can assert exactly when the driver announces a reconnect.
    struct MarkerProbe {
        markers: Arc<Mutex<Vec<Endpoint>>>,
        fail_marker: bool,
    }

    impl Sink for MarkerProbe {
        type Item = ChannelMessage;

        fn record(&mut self, _batch: &[ChannelMessage]) -> kraken_recording::Result<()> {
            Ok(())
        }
    }

    impl CaptureSink for MarkerProbe {
        fn record_reconnect(&mut self, endpoint: Endpoint) -> kraken_recording::Result<()> {
            if self.fail_marker {
                return Err(kraken_recording::Error::Rejected("marker sink down".into()));
            }
            self.markers.lock().unwrap().push(endpoint);
            Ok(())
        }
    }

    /// Queue `events` on a closed broadcast and drain them through [`run`]:
    /// deterministic delivery order, no live socket, no sleeping.
    async fn drain<S>(sink: S, events: Vec<Event>) -> Result<()>
    where
        S: StreamSink<Item = ChannelMessage, Socket = Endpoint> + Send + 'static,
    {
        let (tx, rx) = broadcast::channel(events.len().max(1));
        for event in events {
            tx.send(event).unwrap();
        }
        drop(tx);
        run(sink, rx).await.unwrap()
    }

    fn trade_frame() -> ChannelMessage {
        ChannelMessage::parse(
            r#"{"channel":"trade","type":"update","data":[{"symbol":"BTC/USD","side":"buy",
               "price":50000.1,"qty":0.5,"ord_type":"market","trade_id":1,
               "timestamp":"2026-01-01T00:00:00.000000Z"}]}"#,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_reconnect_delivers_the_marker_to_the_sink() {
        let markers = Arc::new(Mutex::new(Vec::new()));
        let sink = MarkerProbe {
            markers: Arc::clone(&markers),
            fail_marker: false,
        };
        drain(
            sink,
            vec![
                Event::Connected(Endpoint::Public),
                Event::Connected(Endpoint::Public),
            ],
        )
        .await
        .unwrap();
        assert_eq!(*markers.lock().unwrap(), vec![Endpoint::Public]);
    }

    #[tokio::test]
    async fn a_first_connect_emits_no_marker() {
        // Two endpoints connecting for the first time: neither is a reconnect.
        let markers = Arc::new(Mutex::new(Vec::new()));
        let sink = MarkerProbe {
            markers: Arc::clone(&markers),
            fail_marker: false,
        };
        drain(
            sink,
            vec![
                Event::Connected(Endpoint::Public),
                Event::Connected(Endpoint::Auth),
            ],
        )
        .await
        .unwrap();
        assert!(markers.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_reconnect_held_mid_batch_still_delivers_the_marker() {
        // The deferred-event path: the reconnect is pulled while coalescing a
        // data batch, held, and must still reach the sink after the record.
        let markers = Arc::new(Mutex::new(Vec::new()));
        let sink = MarkerProbe {
            markers: Arc::clone(&markers),
            fail_marker: false,
        };
        drain(
            sink,
            vec![
                Event::Connected(Endpoint::Public),
                Event::Message(trade_frame()),
                Event::Connected(Endpoint::Public),
            ],
        )
        .await
        .unwrap();
        assert_eq!(*markers.lock().unwrap(), vec![Endpoint::Public]);
    }

    #[tokio::test]
    async fn a_marker_failure_is_fatal_like_a_record_failure() {
        let sink = MarkerProbe {
            markers: Arc::new(Mutex::new(Vec::new())),
            fail_marker: true,
        };
        let result = drain(
            sink,
            vec![
                Event::Connected(Endpoint::Public),
                Event::Connected(Endpoint::Public),
            ],
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn a_granted_subscription_reaches_the_ack_echo() {
        use crate::{
            commands::test_support::{SharedBuffer, granted_ack},
            output::OutputFormat,
            sink::{AckEcho, stdout::StdoutSink},
        };
        let out = SharedBuffer::default();
        let stdout = StdoutSink::writing_to(OutputFormat::Json, out.clone());
        let ack = granted_ack(Some(7));
        let echo = AckEcho::new(stdout, std::num::NonZeroU64::new(7).unwrap());
        drain(echo, vec![Event::Ack(ack)]).await.unwrap();
        assert!(out.text().contains(r#""req_id":7"#), "{}", out.text());
    }
}
