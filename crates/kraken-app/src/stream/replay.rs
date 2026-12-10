//! A recorded tape replayed through the live capture pipeline.

use super::{Opened, Signal, StreamEvent, bound_by_duration, fan_out};
use crate::errors::Result;
use futures_util::{StreamExt, stream};
use kraken_core::{ChannelMessage, endpoint::Endpoint};
use kraken_recording::{CaptureSink, MarketEvent};
use kraken_session::manifest::SessionSource;
use std::{future::Future, time::Duration};
use tokio::sync::oneshot;

/// A replayed tape's events: it opens once, then yields its frames.
#[derive(Debug, Clone)]
pub(crate) enum ReplayEvent {
    /// The tape is open and pacing: a replay is live from its first instant.
    Opened,
    Frame(ChannelMessage),
}

/// A replay opens no socket; it shares the live capture's socket type so the
/// same sinks record it.
impl StreamEvent for ReplayEvent {
    type Frame = ChannelMessage;
    type Socket = Endpoint;

    fn into_frame(self) -> std::result::Result<ChannelMessage, Self> {
        match self {
            Self::Frame(frame) => Ok(frame),
            other @ Self::Opened => Err(other),
        }
    }

    fn signal(&self) -> Signal<Endpoint> {
        match self {
            Self::Opened => Signal::Ready,
            Self::Frame(_) => Signal::Other,
        }
    }

    /// The caller announces the opening; frames are data.
    fn log(&self) {}
}

/// Replay a tape through the live fan-out, paced and re-stamped to session
/// time, so the re-recorded session outlives its source tape. `source_guard`
/// holds the tape's read lock until teardown.
pub(crate) async fn run_replay<S>(
    frames: Vec<MarketEvent>,
    map: SessionSource,
    ready: Option<oneshot::Sender<()>>,
    sink: S,
    duration: Option<Duration>,
    source_guard: impl Send + 'static,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()>
where
    S: CaptureSink + Send + 'static,
{
    let clock = kraken_replay::PlaybackClock::anchored(map.anchor, map.speed);
    let paced = stream::iter(frames)
        .then(move |event| async move {
            clock.wait_until_due(event.at).await;
            event.frame
        })
        .map(move |frame| restamp(frame, &map));
    let events = stream::iter([ReplayEvent::Opened]).chain(paced);
    // ONE shutdown mechanism, shared with the live path: `fan_out` ends a
    // session by dropping its source. Live, that source is the WS client and
    // dropping it closes the socket, ending the stream. A replay's stream is
    // paced in memory, so dropping the read-lock guard alone can't end it — the
    // pump would sleep out the tape's remaining wall time and wedge the 30s
    // teardown (a Ctrl-C hanging with "the tape may need a manual check"). Tie
    // the paced stream's life to the source instead: end it when a stop signal
    // drops, and hand that signal in AS PART of the source. Now dropping it
    // ends the stream for live and replay alike, through the identical path.
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let events = bound_by_duration(events, duration)
        .take_until(stop_rx)
        .boxed();
    let opened = Opened {
        handle: (source_guard, stop_tx),
        events,
    };
    fan_out(Ok(opened), sink, None, shutdown, ready).await
}

/// Both read backends merge on a frame's payload stamps, so re-stamping onto
/// the session clock keeps the tape interleaved with the account journal.
fn restamp(mut frame: ChannelMessage, map: &SessionSource) -> ReplayEvent {
    let kept = map.restamp(&mut frame);
    if kept > 0 {
        tracing::warn!(
            channel = %frame.channel(),
            stamps = kept,
            "replayed frame keeps tape time on stamps that do not parse"
        );
    }
    ReplayEvent::Frame(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_core::{ChannelData, subscribe::message::MessageType};
    use kraken_recording::{RecordingIntegrity, Sink};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    fn source(anchor: chrono::DateTime<chrono::Utc>) -> SessionSource {
        SessionSource {
            tape: "tape:t".to_string(),
            speed: 1.0,
            anchor,
            started_at: anchor,
            content_hash: None,
        }
    }

    /// `count` empty trade frames, `gap` apart from `anchor`.
    fn trades(
        anchor: chrono::DateTime<chrono::Utc>,
        count: i32,
        gap: chrono::Duration,
    ) -> Vec<MarketEvent> {
        (0..count)
            .map(|i| MarketEvent {
                at: anchor + gap * i,
                seq: i64::from(i),
                frame: ChannelMessage {
                    body: ChannelData::Trade(vec![]),
                    message_type: MessageType::Update,
                    sequence: None,
                },
            })
            .collect()
    }

    /// A [`CaptureSink`] that keeps the frames it records and flags when
    /// `finalize` runs.
    #[derive(Default)]
    struct Recorder {
        frames: Arc<Mutex<Vec<ChannelMessage>>>,
        closed: Arc<AtomicBool>,
    }

    impl Sink for Recorder {
        type Item = ChannelMessage;

        fn record(&mut self, batch: &[ChannelMessage]) -> kraken_recording::Result<()> {
            self.frames.lock().unwrap().extend_from_slice(batch);
            Ok(())
        }
    }

    impl CaptureSink for Recorder {
        fn finalize(self, _summary: RecordingIntegrity) -> kraken_recording::Result<()> {
            self.closed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    /// Readiness fires as the tape opens, and the sink records only the tape's
    /// frames.
    #[tokio::test]
    async fn a_replay_is_ready_as_its_tape_opens() {
        let anchor = chrono::DateTime::<chrono::Utc>::from_timestamp(1_760_000_000, 0).unwrap();
        let recorder = Recorder::default();
        let frames = Arc::clone(&recorder.frames);
        let (ready_tx, ready_rx) = oneshot::channel();

        run_replay(
            trades(anchor, 2, chrono::Duration::zero()),
            source(anchor),
            Some(ready_tx),
            recorder,
            None,
            (),
            std::future::pending(),
        )
        .await
        .unwrap();

        assert!(ready_rx.await.is_ok(), "the opening signals readiness");
        assert_eq!(frames.lock().unwrap().len(), 2);
    }

    /// Regression: a replay's stream is paced in memory, so shutdown must end
    /// the STREAM — dropping the source (a live socket's close) can't on its
    /// own. Without the fix the pump sleeps through the tape's remaining wall
    /// time and wedges the teardown drain, so a Ctrl-C hangs the full 30s
    /// instead of sealing. Frames an hour apart at speed 1 would pace for
    /// ~hours; a 100ms shutdown must end the stream and finalize the sink well
    /// inside a wall-clock second. Real time (not `start_paused`): the point is
    /// precisely that the paced sleep is abandoned promptly, and a wedged pump
    /// trips the outer `timeout` — a clean, non-flaky failure.
    #[tokio::test]
    async fn replay_shutdown_ends_the_paced_stream_without_pacing_the_whole_tape() {
        let anchor = chrono::DateTime::<chrono::Utc>::from_timestamp(1_760_000_000, 0).unwrap();
        let recorder = Recorder::default();
        let closed = Arc::clone(&recorder.closed);

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            run_replay(
                trades(anchor, 3, chrono::Duration::hours(1)),
                source(anchor),
                None,
                recorder,
                None,
                (),
                tokio::time::sleep(Duration::from_millis(100)),
            ),
        )
        .await
        .expect("shutdown ends the paced replay promptly, not after the tape's hours-long span");

        assert!(
            result.is_ok(),
            "shutdown finalizes gracefully, got: {result:?}"
        );
        assert!(
            closed.load(Ordering::SeqCst),
            "the sink is finalized on a shutdown-ended replay, not abandoned"
        );
    }
}
