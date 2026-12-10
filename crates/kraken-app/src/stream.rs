//! Shared streaming lifecycle for subscriptions, sinks, monitoring, and
//! shutdown, for the Spot v2 streams and the Futures v1 feeds alike.

mod event;
mod lifecycle;
mod replay;

use crate::{
    cli::AppContext,
    errors::{KrakenError, Result},
    sink::{StreamSink, driver},
    venue::{AbortCause, Event, FeedEvent, FeedFrame},
};
pub(crate) use event::{Signal, StreamEvent};
use futures_util::{Stream, StreamExt, stream::BoxStream};
use itertools::Itertools;
use kraken_auth::{Engine, EnvNames};
use kraken_core::{
    ChannelMessage, SubscribableChannel, WsSubscription, endpoint::Endpoint,
    error::Error as WsError,
};
pub(crate) use lifecycle::Lifecycle;
pub(crate) use replay::run_replay;
use std::{future::Future, num::NonZeroU64, time::Duration};
use tokio::{
    sync::{broadcast, oneshot},
    task::JoinHandle,
};

/// Independent cursors isolate slow consumers; lag drops old events instead of
/// backpressure.
const EVENT_CAPACITY: usize = 1024;

/// Bounds teardown after the shutdown signal has already been consumed.
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(30);

/// Starts the `--monitor` task on its own cursor of the broadcast.
type StartMonitor<E> = Box<dyn FnOnce(broadcast::Receiver<E>) -> JoinHandle<()> + Send>;

/// What a Spot stream subscribes and how its caller bounds it.
#[derive(Default)]
pub(crate) struct StreamPlan {
    pub(crate) subscriptions: Vec<WsSubscription>,
    /// Stamped on the subscribe requests.
    pub(crate) req_id: Option<NonZeroU64>,
    /// Signalled on the first subscribe ack, dropped unsignalled if none
    /// arrives. What readiness triggers stays with the caller.
    pub(crate) ready: Option<oneshot::Sender<()>>,
    /// A wall-clock window that ends the stream when it elapses.
    pub(crate) duration: Option<Duration>,
}

/// Subscribe the plan's channels and stream frames into `sink` until shutdown.
pub(crate) async fn run<S>(plan: StreamPlan, sink: S, ctx: &AppContext) -> Result<()>
where
    S: StreamSink<Item = ChannelMessage, Socket = Endpoint> + Send + 'static,
{
    let StreamPlan {
        subscriptions,
        req_id,
        ready,
        duration,
    } = plan;
    // Preserve channel classes so token failures can identify unaffected public
    // data.
    let (private_channels, public_channels): (Vec<_>, Vec<_>) = subscriptions
        .iter()
        .map(WsSubscription::channel)
        .partition(|channel| channel.endpoint().requires_token());

    let opened = match ctx.venues.spot_stream(subscriptions, req_id).await {
        Ok((client, events)) => {
            // Report degraded starts distinctly; the connection planner owns skip policy.
            let skipped_private = client.skipped_for_credentials();
            tracing::info!(
                private = private_channels.len().saturating_sub(skipped_private),
                public = public_channels.len(),
                skipped_for_credentials = skipped_private,
                "stream started"
            );
            Ok(Opened {
                handle: client,
                events: bound_by_duration(events, duration),
            })
        }
        Err(WsError::TokenRejected(reason)) => Err(private_token_error(
            &private_channels,
            &public_channels,
            &reason,
        )),
        Err(other) => Err(other.into()),
    };

    let monitor = ctx
        .streaming
        .monitor
        .clone()
        .map(|cfg| -> StartMonitor<Event> {
            Box::new(move |events| tokio::spawn(crate::monitor::run_monitor(events, cfg)))
        });
    fan_out(opened, sink, monitor, shutdown_signal(), ready).await
}

/// Stream one futures feed into `sink` until shutdown, the sink failing (a
/// closed stdout among them), or the feed giving up. `client` owns the feed's
/// connection: dropping it at teardown ends the stream.
pub(crate) async fn run_feed<St, S>(events: St, sink: S, client: impl Send) -> Result<()>
where
    St: Stream<Item = FeedEvent> + Unpin + Send + 'static,
    S: StreamSink<Item = FeedFrame, Socket = ()> + Send + 'static,
{
    let opened = Opened {
        handle: client,
        events,
    };
    fan_out(Ok(opened), sink, None, shutdown_signal(), None).await
}

/// The window ends the stream, not the teardown, so a `--duration` run
/// finalizes its sinks exactly as a source that ends on its own.
fn bound_by_duration<E, St>(stream: St, duration: Option<Duration>) -> BoxStream<'static, E>
where
    St: Stream<Item = E> + Send + 'static,
{
    match duration {
        Some(window) => stream.take_until(tokio::time::sleep(window)).boxed(),
        None => stream.boxed(),
    }
}

/// Resolve when the OS asks the process to stop: Ctrl-C (SIGINT) everywhere,
/// plus SIGTERM and SIGHUP on unix. SIGTERM is what `timeout(1)`, `docker
/// stop`, systemd, and Kubernetes send; SIGHUP is a closed controlling
/// terminal. Catching them (not only SIGINT) lets [`run`] take its graceful
/// path — drop the client so the sink finalizes (final flush / `CHECKPOINT`)
/// and releases its advisory lock, and the session window seals — instead of
/// being terminated mid-session, which would leave an un-checkpointed WAL, a
/// stale `.lock`, and an unsealed (aborted) window behind. A signal whose
/// handler cannot be installed is dropped best-effort; Ctrl-C always covers the
/// session, so the capture is never aborted for want of a handler.
pub(crate) async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())
            .inspect_err(|error| tracing::warn!(%error, "SIGTERM handler install failed"))
            .ok();
        let mut hup = signal(SignalKind::hangup())
            .inspect_err(|error| tracing::warn!(%error, "SIGHUP handler install failed"))
            .ok();
        // A dropped signal source parks forever so it never wins the select;
        // Ctrl-C still covers the session either way.
        let terminate = async {
            match term.as_mut() {
                Some(sig) => sig.recv().await,
                None => std::future::pending().await,
            }
        };
        let hangup = async {
            match hup.as_mut() {
                Some(sig) => sig.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = ctrl_c() => {}
            // `None` (a signal stream closed) must not read as a shutdown.
            Some(()) = terminate => {}
            Some(()) = hangup => {}
        }
    }
    #[cfg(not(unix))]
    ctrl_c().await;
}

/// Resolve on Ctrl-C. A handler failure waits forever instead of resolving:
/// resolving would tear a healthy capture down as if an operator had
/// interrupted it, while the OS default disposition still lets SIGINT kill the
/// process.
async fn ctrl_c() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "Ctrl-C handler failed; graceful shutdown via SIGINT is unavailable");
        std::future::pending::<()>().await;
    }
}

/// Build the auth error for a failed private-endpoint token mint (e.g. an
/// invalid API key). It names the private channels that need credentials and —
/// when the stream also has a public half — the public channels that don't, so
/// the caller can either fix the key or drop the private channels and keep
/// streaming the rest.
///
/// `reason` is the raw upstream message (e.g. `EAPI:Invalid key`). The returned
/// [`KrakenError::Auth`] prepends "Authentication failed: ", so the message is
/// phrased to read as its continuation.
fn private_token_error(
    private: &[SubscribableChannel],
    public: &[SubscribableChannel],
    reason: &str,
) -> KrakenError {
    let join = |channels: &[SubscribableChannel]| channels.iter().join(", ");
    let EnvNames { key, secret } = Engine::Spot.env_names();
    let mut message = format!(
        "the private channels ({}) require valid API credentials — minting the WebSocket token \
         failed: {reason}. Check {key}/{secret}",
        join(private),
    );
    if public.is_empty() {
        message.push('.');
    } else {
        message.push_str(&format!(
            ", or drop them to stream the public channels ({}), which need no authentication.",
            join(public),
        ));
    }
    KrakenError::Auth(message)
}

/// Await the `--monitor` task's final `summary` line and its exit status, if
/// the monitor is running. The caller must already have dropped the client so
/// the broadcast is closed and the task is winding down. A join failure (the
/// task panicked or was cancelled) is returned rather than discarded, so a
/// crashed monitor never passes silently. `Ok(())` when `--monitor` is off.
async fn await_monitor(monitor: Option<JoinHandle<()>>) -> Result<()> {
    let Some(handle) = monitor else {
        return Ok(());
    };
    handle.await.map_err(KrakenError::from)
}

/// Keep `primary` when it failed, folding `secondary` in when it is clean — the
/// session's own error always outranks a diagnostic side-channel's. Each error
/// surfaces exactly once: the survivor through the returned `Result` (rendered
/// as the envelope), a masked secondary through one log line here, at the point
/// it is dropped.
fn keep_first(primary: Result<()>, secondary: Result<()>, secondary_stage: &str) -> Result<()> {
    if let (Err(_), Err(masked)) = (&primary, &secondary) {
        tracing::warn!(
            error = %masked,
            stage = secondary_stage,
            "teardown error masked by the session error"
        );
        return primary;
    }
    primary.and(secondary)
}

/// An opened stream; dropping `handle` is what ends `events`.
struct Opened<H, St> {
    handle: H,
    events: St,
}

/// The pump holds the broadcast's only sender, so the stream ending closes it
/// and both consumers finalize; a second sender here would wedge teardown. A
/// refused stream still ends the monitor with its summary but never the sink.
async fn fan_out<E, H, St, S>(
    opened: Result<Opened<H, St>>,
    sink: S,
    start_monitor: Option<StartMonitor<E>>,
    shutdown: impl Future<Output = ()>,
    ready: Option<oneshot::Sender<()>>,
) -> Result<()>
where
    E: StreamEvent,
    H: Send,
    St: Stream<Item = E> + Unpin + Send + 'static,
    S: StreamSink<Item = E::Frame, Socket = E::Socket> + Send + 'static,
{
    let (fanout_tx, _) = broadcast::channel(EVENT_CAPACITY);

    let monitor_task = start_monitor.map(|start| start(fanout_tx.subscribe()));

    let Opened { handle, events } = match opened {
        Ok(opened) => opened,
        Err(refused) => {
            drop(fanout_tx);
            let monitor_result = drain("monitor", await_monitor(monitor_task)).await;
            return keep_first(Err(refused), monitor_result, "monitor");
        }
    };

    let mut sink_task = driver::run(sink, fanout_tx.subscribe());

    // Spawn last: a receiver misses anything sent before it subscribes.
    let pump_task = tokio::spawn(pump_events(events, fanout_tx, ready));

    tokio::pin!(shutdown);
    // Run until the first of: an OS shutdown signal, or the sink finishing first (a
    // fatal write error, or a source stream that ends on its own). Awaiting
    // `&mut sink_task` is cancel-safe — if shutdown wins, the spawned sink task
    // keeps running and we resume the same handle below; if the sink wins, we
    // capture its result *here*, because a `JoinHandle` panics if polled
    // again after it has completed.
    let sink_done = tokio::select! {
        _ = &mut shutdown => None,
        result = &mut sink_task => Some(result),
    };

    drop(handle);

    // Drain the three stages concurrently, each bounded by TEARDOWN_TIMEOUT — the
    // signal listener is consumed by now, so the window an operator's repeat
    // Ctrl-C falls on deaf ears is one timeout, never their sum. Causality
    // flows through the broadcast, not the await order: the pump ends when the
    // stream ends (the source was just dropped) and its sole sender drops,
    // which is what lets the sink and monitor observe `Closed` and
    // finalize. The sink reuses its result if it won the race above; a timeout
    // abandons the task, it cannot cancel a blocking close — `main` bounds the
    // runtime's own shutdown for that. A pump that died (panicked or was
    // aborted) ended the broadcast *early* — the consumers then finalized on a
    // silently truncated stream — so its join failure is a session error, not a
    // log line.
    let (stream_result, pump_result, monitor_result) = tokio::join!(
        async {
            match sink_done {
                Some(join) => join.map_err(KrakenError::from).and_then(|result| result),
                None => drain("sink finalization", flat_join(sink_task)).await,
            }
        },
        drain("event pump", flat_join(pump_task)),
        drain("monitor", await_monitor(monitor_task)),
    );
    keep_first(
        keep_first(stream_result, pump_result, "event pump"),
        monitor_result,
        "monitor",
    )
}

/// Run one teardown drain, bounded by [`TEARDOWN_TIMEOUT`]; expiry becomes the
/// named stage's [`teardown_timeout`] error.
async fn drain(stage: &str, task: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::time::timeout(TEARDOWN_TIMEOUT, task)
        .await
        .unwrap_or_else(|_| Err(teardown_timeout(stage)))
}

/// Flatten a spawned drain's join outcome into its task result.
async fn flat_join(handle: JoinHandle<Result<()>>) -> Result<()> {
    handle
        .await
        .map_err(KrakenError::from)
        .and_then(|result| result)
}

/// The error for a teardown stage that outlived [`TEARDOWN_TIMEOUT`]. The stage
/// is named so the operator knows which finalizer wedged — and that the tape
/// may need a manual check, since a sink that never closed stamped no summary
/// metadata.
fn teardown_timeout(stage: &str) -> KrakenError {
    KrakenError::Task(format!(
        "{stage} did not finish within {}s of shutdown; a wedged finalizer was abandoned and the \
         tape may need a manual check",
        TEARDOWN_TIMEOUT.as_secs()
    ))
}

/// Runs until the stream ends or no receiver is left. A degrading failure fails
/// the session once the stream ends; a stream-ending one ends it at once.
async fn pump_events<E, S>(
    mut stream: S,
    tx: broadcast::Sender<E>,
    mut ready: Option<oneshot::Sender<()>>,
) -> Result<()>
where
    E: StreamEvent,
    S: futures_util::Stream<Item = E> + Unpin,
{
    let mut failed: Option<KrakenError> = None;
    while let Some(event) = stream.next().await {
        let mut ends_stream = false;
        match event.signal() {
            Signal::Ready => {
                if let Some(signal) = ready.take()
                    && signal.send(()).is_err()
                {
                    // The caller stopped listening for readiness; the stream itself
                    // is unaffected.
                    tracing::debug!("readiness signal dropped: no listener");
                }
            }
            // The first failure names the session error unless a later one ends
            // the stream; a dropped degrade was already warned by its actor.
            Signal::Failed {
                error,
                ends_stream: ends,
            } => {
                ends_stream = ends;
                if failed.is_none() || ends {
                    failed = Some(error);
                }
            }
            Signal::Connected(_) | Signal::Unparsed | Signal::Other => {}
        }
        if tx.send(event).is_err() || ends_stream {
            break;
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The session error for a connection that gave up, naming the endpoint. An
/// auth failure stays `Auth`; a throttle keeps its `rate_limit` guidance.
fn abort_error(endpoint: kraken_core::endpoint::Endpoint, cause: &AbortCause) -> KrakenError {
    let gave_up = format!("the {endpoint} connection gave up: {cause}");
    // `Auth`'s Display prepends "Authentication failed: ", so the context is
    // appended rather than leading — never "Authentication failed: the auth
    // connection gave up: ...".
    let auth = || KrakenError::Auth(format!("{cause} (the {endpoint} connection gave up)"));
    match cause {
        // Unlike `From<kraken_core::Error>`, only a credentials failure is `auth`
        // and only a throttle `rate_limit`; every other give-up is `websocket`.
        AbortCause::RetriesExhausted { last_error, .. } => match last_error.as_deref() {
            Some(error) if error.is_credentials_failure() => auth(),
            // A throttle keeps its `rate_limit` guidance, so a supervisor does not
            // restart straight into it.
            Some(WsError::MintThrottled(source)) => match source.downcast_ref::<KrakenError>() {
                Some(KrakenError::RateLimit {
                    suggestion,
                    retryable,
                    docs_url,
                    ..
                }) => KrakenError::RateLimit {
                    message: gave_up,
                    suggestion: suggestion.clone(),
                    retryable: *retryable,
                    docs_url: docs_url.clone(),
                },
                _ => KrakenError::websocket(gave_up),
            },
            // Any other mint failure (outage, nonce, 5xx, decode), a hung mint, a dial
            // or transport failure, or a last session that dropped.
            _ => KrakenError::websocket(gave_up),
        },
        AbortCause::AllSubscriptionsRejected {
            reason: Some(reason),
        } => match KrakenError::from_kraken_error(reason) {
            KrakenError::Auth(_) => auth(),
            classified => classified.reword(|_| gave_up),
        },
        AbortCause::AllSubscriptionsRejected { reason: None } => KrakenError::Api(gave_up),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{errors::ErrorCategory, output::OutputFormat, sink::stdout::StdoutSink};
    use kraken_recording::CaptureSink;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    /// A subscribe ack event, as the server would send after a successful
    /// subscribe.
    fn ack() -> Event {
        let frame = r#"{"method":"subscribe","success":true}"#;
        match frame.parse().expect("a minimal subscribe ack classifies") {
            kraken_core::Inbound::Method(resp) => Event::Ack(resp),
            other => panic!("expected a method reply, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn pump_forwards_every_event_then_closes_when_the_stream_ends() {
        // The fan-out contract: each event reaches a subscribed consumer in order, and
        // the broadcast closes once the source stream ends (so consumers see
        // `Closed` and finalize).
        let (tx, mut rx) = broadcast::channel(16);
        let events = vec![Event::Connected(Endpoint::Public), Event::Heartbeat];
        pump_events(futures_util::stream::iter(events), tx, None)
            .await
            .unwrap();

        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Connected(Endpoint::Public))
        ));
        assert!(matches!(rx.try_recv(), Ok(Event::Heartbeat)));
        assert!(matches!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        ));
    }

    #[tokio::test]
    async fn pump_stops_once_every_receiver_is_gone() {
        // A stream nobody reads must wind down, not spin: with no receiver the first
        // send fails and the pump returns at once, even though the source could
        // yield forever.
        let (tx, rx) = broadcast::channel(16);
        drop(rx);
        let forever = futures_util::stream::iter(std::iter::repeat_with(|| Event::Heartbeat));
        tokio::time::timeout(Duration::from_secs(1), pump_events(forever, tx, None))
            .await
            .expect("pump must stop promptly once no receiver remains")
            .unwrap();
    }

    #[tokio::test]
    async fn an_abort_fails_the_pump_classified_by_its_server_reason() {
        // The session must end as an error (the binary maps Err to a non-zero exit),
        // and a permission rejection routes on `auth` — not flattened to `api`.
        let (tx, _rx) = broadcast::channel(16);
        let events = vec![Event::Aborted {
            endpoint: Endpoint::Auth,
            cause: AbortCause::AllSubscriptionsRejected {
                reason: Some("EGeneral:Permission denied".into()),
            },
        }];
        let err = pump_events(futures_util::stream::iter(events), tx, None)
            .await
            .expect_err("an aborted connection must fail the session");
        assert_eq!(err.category(), ErrorCategory::Auth);
        assert!(
            err.to_string().contains("EGeneral:Permission denied"),
            "the server reason must survive into the envelope: {err}"
        );
    }

    #[tokio::test]
    async fn an_abort_degrades_the_stream_instead_of_truncating_it() {
        // One endpoint giving up must not tear down its siblings' capture: the abort
        // is forwarded (the consumers see the endpoint die), later events keep
        // flowing, and the recorded abort fails the session only once the stream ends.
        let (tx, mut rx) = broadcast::channel(16);
        let events = vec![
            Event::Aborted {
                endpoint: Endpoint::Auth,
                cause: AbortCause::AllSubscriptionsRejected {
                    reason: Some("EGeneral:Permission denied".into()),
                },
            },
            Event::Heartbeat,
        ];
        let err = pump_events(futures_util::stream::iter(events), tx, None)
            .await
            .expect_err("the session still ends as an error");
        assert!(matches!(rx.try_recv(), Ok(Event::Aborted { .. })));
        assert!(
            matches!(rx.try_recv(), Ok(Event::Heartbeat)),
            "events after the abort must keep flowing to consumers"
        );
        assert_eq!(err.category(), ErrorCategory::Auth);
    }

    #[test]
    fn a_stream_that_gave_up_on_a_rejected_key_is_an_auth_error() {
        let err = abort_error(
            Endpoint::Auth,
            &AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: Some(Arc::new(WsError::TokenRejected("EAPI:Invalid key".into()))),
            },
        );
        assert_eq!(err.category(), ErrorCategory::Auth);
        assert!(err.to_string().contains("12 reconnect attempts"), "{err}");
    }

    /// The CLI rejects an expired sign-in key itself, with no Kraken wire code;
    /// the typed rejection still reads as `auth`, so agents log in again.
    #[test]
    fn a_stream_that_gave_up_on_an_expired_sign_in_key_is_an_auth_error() {
        let err = abort_error(
            Endpoint::Auth,
            &AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: Some(Arc::new(WsError::TokenRejected(
                    crate::errors::SIGN_IN_KEY_EXPIRED.into(),
                ))),
            },
        );
        assert_eq!(err.category(), ErrorCategory::Auth);
        assert!(err.to_string().contains("kraken auth login"), "{err}");
    }

    /// A dead host is a retryable connection failure, not a parameter error.
    #[test]
    fn a_stream_that_gave_up_on_a_dead_host_is_a_websocket_error() {
        let err = abort_error(
            Endpoint::Public,
            &AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: Some(Arc::new(WsError::Transport("connection refused".into()))),
            },
        );
        assert_eq!(err.category(), ErrorCategory::WebSocket);
        assert!(err.to_string().contains("12 reconnect attempts"), "{err}");
    }

    /// A throttled mint must not end as a bare `websocket` error: a supervisor
    /// that restarts on it would send more signed mints into the throttle.
    #[test]
    fn a_stream_that_gave_up_on_a_throttled_mint_keeps_the_rate_limit_guidance() {
        let throttled = KrakenError::from_kraken_error("EAPI:Rate limit exceeded");
        let err = abort_error(
            Endpoint::Auth,
            &AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: Some(Arc::new(WsError::MintThrottled(Box::new(throttled)))),
            },
        );
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert!(envelope.get("suggestion").is_some(), "{envelope}");
    }

    /// A mint outage is transient: it must stay retryable, not read as a
    /// parameter error.
    #[test]
    fn a_stream_that_gave_up_on_a_mint_outage_is_a_websocket_error() {
        let outage = KrakenError::from_kraken_error("EService:Unavailable");
        let err = abort_error(
            Endpoint::Auth,
            &AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: Some(Arc::new(WsError::MintFailed(Box::new(outage)))),
            },
        );
        assert_eq!(err.category(), ErrorCategory::WebSocket);
    }

    /// With public and private channels, one endpoint spending its budget must
    /// end the session, not leave it streaming on half its feed for good.
    #[tokio::test]
    async fn a_spent_budget_on_one_endpoint_ends_the_whole_stream() {
        let (tx, mut rx) = broadcast::channel(16);
        let events = futures_util::stream::iter([Event::Aborted {
            endpoint: Endpoint::Public,
            cause: AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: None,
            },
        }])
        .chain(futures_util::stream::pending());
        let err = tokio::time::timeout(Duration::from_secs(1), pump_events(events, tx, None))
            .await
            .expect("a spent budget must end the pump while the other endpoint streams on")
            .unwrap_err();
        assert_eq!(err.category(), ErrorCategory::WebSocket);
        assert!(
            matches!(rx.try_recv(), Ok(Event::Aborted { .. })),
            "the abort must reach the sink and monitor before the pump ends"
        );
    }

    /// A give-up after an earlier degrade is what ends the stream, so it names
    /// the error: a supervisor must see the retryable `websocket`.
    #[tokio::test]
    async fn a_give_up_after_a_degrade_names_the_session_error() {
        let (tx, _rx) = broadcast::channel(16);
        let events = futures_util::stream::iter([
            Event::Aborted {
                endpoint: Endpoint::Auth,
                cause: AbortCause::AllSubscriptionsRejected {
                    reason: Some("EAPI:Invalid key".into()),
                },
            },
            Event::Aborted {
                endpoint: Endpoint::Public,
                cause: AbortCause::RetriesExhausted {
                    attempts: 12,
                    last_error: None,
                },
            },
        ])
        .chain(futures_util::stream::pending());
        let err = tokio::time::timeout(Duration::from_secs(1), pump_events(events, tx, None))
            .await
            .expect("the give-up must end the pump")
            .unwrap_err();
        assert_eq!(err.category(), ErrorCategory::WebSocket);
    }

    /// A hung token mint is transient too: the give-up stays retryable.
    #[test]
    fn a_stream_that_gave_up_on_a_hung_mint_is_a_websocket_error() {
        let err = abort_error(
            Endpoint::Auth,
            &AbortCause::RetriesExhausted {
                attempts: 12,
                last_error: Some(Arc::new(WsError::MintTimeout(Duration::from_secs(10)))),
            },
        );
        assert_eq!(err.category(), ErrorCategory::WebSocket);
    }

    #[test]
    fn a_rate_limited_abort_keeps_the_rate_limit_guidance() {
        // The classified reason crosses whole: the envelope keeps the RateLimit
        // guidance fields instead of a bare category rebuilt around the message.
        let err = abort_error(
            Endpoint::Auth,
            &AbortCause::AllSubscriptionsRejected {
                reason: Some("EOrder:Rate limit exceeded".into()),
            },
        );
        assert!(matches!(err, KrakenError::RateLimit { .. }), "got: {err:?}");
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert!(
            envelope.get("suggestion").is_some(),
            "the guidance must survive the abort: {envelope}"
        );
        assert!(err.to_string().contains("connection gave up"), "{err}");
    }

    #[tokio::test]
    async fn an_abort_without_a_server_reason_stays_api() {
        let (tx, _rx) = broadcast::channel(16);
        let events = vec![Event::Aborted {
            endpoint: Endpoint::Auth,
            cause: AbortCause::AllSubscriptionsRejected { reason: None },
        }];
        let err = pump_events(futures_util::stream::iter(events), tx, None)
            .await
            .expect_err("an aborted connection must fail the session");
        assert_eq!(err.category(), ErrorCategory::Api);
    }

    #[tokio::test]
    async fn ready_signals_on_the_first_ack_and_never_without_one() {
        // Readiness is the first subscribe ack, not the connect: a session that
        // connects but never acks (unreachable venue, rejected subscribe) must
        // not signal — its sender drops unfired, so the receiver resolves Err.
        // (Once-only is the oneshot's type.)
        let (ready_tx, ready_rx) = oneshot::channel();
        let (tx, _rx) = broadcast::channel(16);
        pump_events(
            futures_util::stream::iter(vec![Event::Connected(Endpoint::Public)]),
            tx,
            Some(ready_tx),
        )
        .await
        .unwrap();
        assert!(ready_rx.await.is_err(), "no ack, no readiness");

        let (ready_tx, ready_rx) = oneshot::channel();
        let (tx, _rx) = broadcast::channel(16);
        pump_events(
            futures_util::stream::iter(vec![
                Event::Connected(Endpoint::Public),
                ack(),
                ack(),
                Event::Heartbeat,
            ]),
            tx,
            Some(ready_tx),
        )
        .await
        .unwrap();
        assert!(ready_rx.await.is_ok(), "the first ack signals readiness");
    }

    #[tokio::test]
    async fn a_dropped_ready_receiver_does_not_disturb_the_stream() {
        // The caller may stop caring about readiness (its announce path is gone); the
        // pump must keep forwarding regardless.
        let (ready_tx, ready_rx) = oneshot::channel();
        drop(ready_rx);
        let (tx, mut rx) = broadcast::channel(16);
        pump_events(
            futures_util::stream::iter(vec![ack(), Event::Heartbeat]),
            tx,
            Some(ready_tx),
        )
        .await
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Event::Ack(_))));
        assert!(matches!(rx.try_recv(), Ok(Event::Heartbeat)));
    }

    #[test]
    fn private_token_error_names_both_halves_with_a_single_prefix() {
        let err = private_token_error(
            &[
                SubscribableChannel::Executions,
                SubscribableChannel::Balances,
            ],
            &[SubscribableChannel::Ticker, SubscribableChannel::Book],
            "EAPI:Invalid key",
        );
        assert_eq!(err.category(), ErrorCategory::Auth);
        let message = err.to_string();
        // The "Authentication failed: " prefix appears exactly once — the doubling bug
        // is gone.
        assert_eq!(
            message.matches("Authentication failed:").count(),
            1,
            "got: {message}"
        );
        // Both the private channels that need auth and the public ones that don't are
        // named, along with the raw upstream reason.
        assert!(message.contains("executions, balances"), "got: {message}");
        assert!(message.contains("ticker, book"), "got: {message}");
        assert!(message.contains("EAPI:Invalid key"), "got: {message}");
    }

    #[test]
    fn private_token_error_omits_the_public_clause_when_all_channels_are_private() {
        let err = private_token_error(&[SubscribableChannel::Executions], &[], "EAPI:Invalid key");
        let message = err.to_string();
        assert!(message.contains("executions"), "got: {message}");
        // No public half to fall back to, so no "drop them to stream..." suggestion.
        assert!(!message.contains("drop them"), "got: {message}");
    }

    #[test]
    fn stream_error_outranks_a_masked_teardown_error() {
        let stream_err = || KrakenError::websocket("stream boom");
        let monitor_err = || KrakenError::Task("monitor panicked".into());
        // A real stream error wins, even when the monitor also failed to join (the
        // masked error is logged, not returned).
        assert!(matches!(
            keep_first(Err(stream_err()), Err(monitor_err()), "monitor"),
            Err(KrakenError::WebSocket { .. })
        ));
        // A monitor join failure surfaces only once the stream itself succeeded.
        assert!(matches!(
            keep_first(Ok(()), Err(monitor_err()), "monitor"),
            Err(KrakenError::Task(_))
        ));
        assert!(keep_first(Ok(()), Ok(()), "monitor").is_ok());
    }

    /// An opened stream of `events` that nothing else owns.
    fn opened<E>(
        events: Vec<E>,
    ) -> Result<Opened<(), futures_util::stream::Iter<std::vec::IntoIter<E>>>> {
        Ok(Opened {
            handle: (),
            events: futures_util::stream::iter(events),
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_wedged_teardown_surfaces_as_an_error_instead_of_hanging() {
        // Shutdown fires immediately and the stream ends, but the monitor never
        // finishes — a stand-in for any wedged finalizer, such as a sink stuck in a
        // blocking `CHECKPOINT`. The monitor is the stage a test can wedge without
        // a blocking-pool thread, which would inhibit tokio's paused auto-advance
        // so the timeout under test could never fire in virtual time. The drains
        // must give up after TEARDOWN_TIMEOUT (virtual time) and name the wedged
        // stage — not hang for SIGKILL.
        let wedged: StartMonitor<Event> = Box::new(|_events| tokio::spawn(std::future::pending()));
        let sink = ClosingSink {
            closed: Arc::default(),
        };
        let result = tokio::time::timeout(
            TEARDOWN_TIMEOUT * 4,
            fan_out(
                opened(Vec::<Event>::new()),
                sink,
                Some(wedged),
                std::future::ready(()),
                None,
            ),
        )
        .await
        .expect("fan_out must not outlive the teardown timeouts");
        let err = result.expect_err("a wedged teardown is an error");
        assert!(
            err.to_string().contains("monitor did not finish"),
            "got: {err}"
        );
    }

    /// A monitor that reports, once its broadcast closes, how many events it
    /// saw.
    fn counting_monitor() -> (StartMonitor<Event>, oneshot::Receiver<usize>) {
        let (seen_tx, seen_rx) = oneshot::channel();
        let start: StartMonitor<Event> = Box::new(move |mut events| {
            tokio::spawn(async move {
                let mut seen = 0;
                while events.recv().await.is_ok() {
                    seen += 1;
                }
                seen_tx.send(seen).expect("the test awaits the count");
            })
        });
        (start, seen_rx)
    }

    fn refused() -> Result<Opened<(), futures_util::stream::Empty<Event>>> {
        Err(KrakenError::Auth("the token mint was rejected".into()))
    }

    /// Every monitored session ends with the monitor's summary, one refused
    /// before a socket opened included; the refusal stays the session's error.
    #[tokio::test]
    async fn a_refused_stream_still_ends_through_the_monitor() {
        let (monitor, seen) = counting_monitor();
        let sink = ClosingSink {
            closed: Arc::default(),
        };
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            fan_out(refused(), sink, Some(monitor), std::future::pending(), None),
        )
        .await
        .expect("a refused stream ends at once");

        assert_eq!(result.unwrap_err().category(), ErrorCategory::Auth);
        assert_eq!(
            seen.await.unwrap(),
            0,
            "the summary covers an empty session"
        );
    }

    /// A refused stream captured nothing, so its tape is left as it was opened
    /// rather than sealed with an integrity summary.
    #[tokio::test]
    async fn a_refused_stream_never_finalizes_its_sink() {
        let closed = Arc::new(AtomicBool::new(false));
        let sink = ClosingSink {
            closed: Arc::clone(&closed),
        };
        let result = fan_out(refused(), sink, None, std::future::pending(), None).await;

        assert!(result.is_err());
        assert!(!closed.load(Ordering::SeqCst));
    }

    /// A monitor task that dies (aborted here) surfaces, never swallowed.
    #[tokio::test]
    async fn await_monitor_surfaces_a_dead_task() {
        let handle = tokio::spawn(std::future::pending::<()>());
        handle.abort();
        assert!(matches!(
            await_monitor(Some(handle)).await,
            Err(KrakenError::Task(_))
        ));
    }

    /// A [`CaptureSink`] that records nothing and flags when `finalize` runs,
    /// so a test can assert the fan-out drove it all the way to
    /// finalization.
    struct ClosingSink {
        closed: Arc<AtomicBool>,
    }

    impl kraken_recording::Sink for ClosingSink {
        type Item = kraken_core::ChannelMessage;

        fn record(
            &mut self,
            _batch: &[kraken_core::ChannelMessage],
        ) -> kraken_recording::Result<()> {
            Ok(())
        }
    }

    impl CaptureSink for ClosingSink {
        fn finalize(
            self,
            _summary: kraken_recording::RecordingIntegrity,
        ) -> kraken_recording::Result<()> {
            self.closed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    /// A live feed ends only because its handle drops, as a client's drop
    /// closes its socket: shutdown takes that path and still ends cleanly.
    #[tokio::test]
    async fn shutdown_ends_an_open_stream_cleanly() {
        let (handle, feed) = tokio::sync::mpsc::unbounded_channel::<Event>();
        let events = tokio_stream::wrappers::UnboundedReceiverStream::new(feed);
        let closed = Arc::new(AtomicBool::new(false));
        let sink = ClosingSink {
            closed: Arc::clone(&closed),
        };
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            fan_out(
                Ok(Opened { handle, events }),
                sink,
                None,
                std::future::ready(()),
                None,
            ),
        )
        .await
        .expect("shutdown must end a stream that is still open");

        assert!(result.is_ok(), "a shutdown is a clean end, got: {result:?}");
        assert!(closed.load(Ordering::SeqCst), "the sink must be finalized");
    }

    #[tokio::test]
    async fn fan_out_finalizes_when_the_source_stream_ends() {
        // The pump must own the only sender or the sink can wait forever for closure.
        let closed = Arc::new(AtomicBool::new(false));
        let sink = ClosingSink {
            closed: Arc::clone(&closed),
        };
        let events = vec![
            Event::Connected(Endpoint::Public),
            Event::Heartbeat,
            Event::Disconnected(Endpoint::Public),
        ];
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            fan_out(
                opened(events),
                sink,
                None,
                std::future::pending::<()>(),
                None,
            ),
        )
        .await
        .expect("fan_out must not hang once the source stream ends");

        assert!(result.is_ok(), "clean teardown expected, got: {result:?}");
        assert!(
            closed.load(Ordering::SeqCst),
            "the sink must be closed on teardown"
        );
    }

    /// stdout in memory, shared so the test reads what the sink wrote.
    #[derive(Clone, Default)]
    struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A stdout whose reader left, as `| head -1` leaves it.
    struct ClosedPipe;

    impl std::io::Write for ClosedPipe {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }

    fn feed_frame(text: &str) -> FeedEvent {
        FeedEvent::Frame(text.parse().expect("a canned frame is JSON"))
    }

    const TICKER: &str = r#"{"feed":"ticker", "product_id":"PF_XBTUSD","bid":34832.5,"funding_rate":1.18618294980175181e-7,"suspended":false}"#;
    const BOOK: &str = r#"{"feed":"book","product_id":"PF_XBTUSD","side":"sell","seq":4,"price":34900.0,"qty":0,"timestamp":1612269825817}"#;

    /// Only data frames print, one JSON line each; the venue's numbers come
    /// back digit for digit.
    #[tokio::test]
    async fn a_futures_feed_prints_each_data_frame_as_one_json_line() {
        let stdout = Captured::default();
        let sink = StdoutSink::<FeedFrame, _>::writing_to(OutputFormat::Json, stdout.clone());
        let events = futures_util::stream::iter([
            FeedEvent::Connected,
            feed_frame(TICKER),
            FeedEvent::ParseFailure,
            FeedEvent::Disconnected,
            FeedEvent::Connected,
            feed_frame(BOOK),
        ]);

        tokio::time::timeout(Duration::from_secs(5), run_feed(events, sink, ()))
            .await
            .expect("a finite feed ends")
            .unwrap();

        let printed = String::from_utf8(stdout.0.lock().unwrap().clone()).unwrap();
        assert_eq!(
            printed,
            concat!(
                r#"{"feed":"ticker","product_id":"PF_XBTUSD","bid":34832.5,"funding_rate":1.18618294980175181e-7,"suspended":false}"#,
                "\n",
                r#"{"feed":"book","product_id":"PF_XBTUSD","side":"sell","seq":4,"price":34900.0,"qty":0,"timestamp":1612269825817}"#,
                "\n",
            )
        );
    }

    /// Bug: the futures stream swallowed a broken pipe, so `… | head -1`
    /// streamed on forever into a dead pipe.
    #[tokio::test]
    async fn a_closed_stdout_ends_a_futures_stream() {
        let (client, events) = tokio::sync::mpsc::unbounded_channel();
        client.send(feed_frame(TICKER)).unwrap();
        let events = tokio_stream::wrappers::UnboundedReceiverStream::new(events);
        let sink = StdoutSink::<FeedFrame, _>::writing_to(OutputFormat::Json, ClosedPipe);

        let ended = tokio::time::timeout(Duration::from_secs(5), run_feed(events, sink, client))
            .await
            .expect("a closed stdout ends the stream");

        assert_eq!(ended.unwrap_err().category(), ErrorCategory::Io);
    }
}
