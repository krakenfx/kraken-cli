use crate::{
    cli::AppContext,
    commands::subscription::plan_subscriptions,
    config,
    errors::Result,
    record::{RecordFormat, resolve_targets},
    sink::fanout::Fanout,
    stream::StreamPlan,
};
use chrono::Utc;
use itertools::Itertools;
use kraken_contract::record::RecordCommand;
use kraken_core::WsSubscription;
use kraken_recording::{RecordingDeclaration, TapeBackend, TapeRef, schema};
use std::path::{Path, PathBuf};

/// Plan what record captures: market-data channels only. Any channel the
/// recording schema can't store (e.g. the `executions`/`balances` account
/// feeds) is rejected up front — before planning a subscription or opening an
/// authenticated socket.
fn plan(cmd: &RecordCommand) -> Result<Vec<WsSubscription>> {
    kraken_recording::ensure_recordable(&cmd.channels)?;
    plan_subscriptions(&cmd.symbols, &cmd.channels, &cmd.options)
}

/// Run `kraken record`: plan the subscriptions, open the tape up front, then
/// stream through the shared [`stream::run`](crate::stream::run) driver into
/// the durable [`Sink`](kraken_recording::Sink) backend. The same `plan → build
/// sink → stream` flow `streamd` takes — record only swaps the stdout sink for
/// a persisting one, routing lifecycle diagnostics to stderr so stdout stays
/// clean. Socket drops are retried by the engine on a paced backoff — the
/// session ends on shutdown, a fatal sink error, every subscription being
/// rejected, or a spent reconnect budget; the result folds that with the sink's
/// finalize (stamp/checkpoint) outcome.
pub(crate) async fn execute(cmd: &RecordCommand, ctx: &AppContext) -> Result<()> {
    // Derive the tape metadata from the planned subscriptions, then stream them.
    let ws_subscriptions = plan(cmd)?;

    // Market memory is global (never workspace-scoped): every tape recorded
    // anywhere is available to every workspace's lab, so the library compounds.
    let base = config::config_dir()?;
    // Reduce the name to one safe path segment so it cannot escape the tape
    // library.
    let tape_id = kraken_recording::sanitize_id(&cmd.tape);
    let meta = RecordingDeclaration {
        source: schema::SOURCE.to_string(),
        symbols: ws_subscriptions
            .iter()
            .flat_map(|sub| sub.symbols().iter().cloned())
            .unique()
            .collect(),
        channels: ws_subscriptions
            .iter()
            .map(|sub| sub.channel().to_string())
            .unique()
            .collect(),
        window_start: Utc::now(),
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
    };

    // Open every requested sink up front (a busy tape or incompatible schema fails
    // here, before any socket opens), then stream through the shared
    // `stream::run` driver into the fan-out, which persists to each durable
    // backend and best-effort echoes to stdout.
    let plan = resolve_targets(&cmd.to);
    // Probed before the sinks open, since opening creates the requested files.
    let requested: Vec<TapeBackend> = plan
        .durables
        .iter()
        .copied()
        .map(TapeBackend::from)
        .collect();
    let skipped = left_behind(
        &kraken_recording::backends_at_rest(&base, &tape_id),
        &requested,
    );
    let tapes: Vec<PathBuf> = plan
        .durables
        .iter()
        .map(|backend| kraken_recording::resolve(&base, &tape_id, backend.extension()))
        .collect();
    let fanout = Fanout::build(&plan, &meta, ctx.format, |backend| {
        kraken_recording::resolve(&base, &tape_id, backend.extension())
    })?;

    if !skipped.is_empty() {
        eprintln!("{}", left_behind_line(&tape_id, &skipped));
    }

    // Every sink is open now (locks acquired, schemas ensured), so announce capture
    // start on stderr — one line per durable backend — before the socket opens.
    // It never prints for a run that failed to open; stdout stays reserved for
    // the data itself.
    for (backend, path) in plan.durables.iter().zip(&tapes) {
        eprintln!("{}", started_line(path, &meta, *backend));
    }

    let plan = StreamPlan {
        subscriptions: ws_subscriptions,
        ..StreamPlan::default()
    };
    let result = crate::stream::run(plan, fanout, ctx).await;

    // Only a session that actually finalized gets the summary: a failed session's
    // stderr must read started → error, not started → summary, or a wrapper
    // tailing the lifecycle records a completed capture for a recording that
    // never streamed.
    if result.is_ok() {
        // The captured-frame count (identical across mirrored backends, so read
        // it from the first) turns a quiet-market tape from a silent unknown
        // into an honest "0 events".
        let events = tapes
            .first()
            .and_then(|path| kraken_recording::frame_count(path));
        eprintln!("{}", summary_line(&tapes, events));
    }

    result
}

/// The backends at rest that an append leaves at their last window. Only a run
/// that extends a backend the tape already has is an append.
fn left_behind(at_rest: &[TapeBackend], requested: &[TapeBackend]) -> Vec<TapeBackend> {
    if !at_rest.iter().any(|backend| requested.contains(backend)) {
        return Vec::new();
    }
    at_rest
        .iter()
        .copied()
        .filter(|backend| !requested.contains(backend))
        .collect()
}

/// A `record` notice for stderr naming the backends this append leaves behind.
fn left_behind_line(tape_id: &str, backends: &[TapeBackend]) -> String {
    serde_json::json!({
        "event": "record",
        "type": "backends_left_behind",
        "ts": Utc::now(),
        "ref": TapeRef::Recording { name: tape_id.to_owned() }.to_string(),
        "backends": backends,
        "hint": "add them to --to to keep the tape's backends in step",
    })
    .to_string()
}

/// A one-line `record` notice for stderr announcing capture has begun — emitted
/// once the tape is open (lock acquired, schema ensured) and streaming is about
/// to start, so it never prints for a session that failed to open. Mirrors
/// [`summary_line`]; stdout stays data.
fn started_line(tape: &Path, meta: &RecordingDeclaration, format: RecordFormat) -> String {
    serde_json::json!({
        "event": "record",
        "type": "started",
        "ts": Utc::now(),
        "tape": tape.display().to_string(),
        "format": format.extension(),
        "symbols": meta.symbols,
        "channels": meta.channels,
    })
    .to_string()
}

/// A one-line `record` summary for stderr naming where the capture landed —
/// stdout is reserved for the data itself.
fn summary_line(tapes: &[PathBuf], events: Option<u64>) -> String {
    let tapes: Vec<String> = tapes.iter().map(|p| p.display().to_string()).collect();
    serde_json::json!({
        "event": "record",
        "type": "summary",
        "ts": Utc::now(),
        "tapes": tapes,
        "events": events,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_contract::{subscription::SubscriptionOptions, value_types::SinkTarget};
    use kraken_core::SubscribableChannel;

    fn args(symbols: &[&str], channels: &[SubscribableChannel]) -> RecordCommand {
        RecordCommand {
            symbols: symbols.iter().map(|s| (*s).to_string()).collect(),
            channels: channels.to_vec(),
            options: SubscriptionOptions::default(),
            to: vec![SinkTarget::Jsonl],
            tape: "ds".into(),
        }
    }

    /// Resolve a record command into the subscriptions it streams, mirroring
    /// streamd.
    fn subscriptions(cmd: &RecordCommand) -> Vec<WsSubscription> {
        plan(cmd).expect("expected a streaming plan")
    }

    #[test]
    fn started_line_names_the_tape_and_what_is_recorded() {
        let meta = RecordingDeclaration {
            source: schema::SOURCE.to_string(),
            symbols: vec!["BTC/USD".into(), "ETH/USD".into()],
            channels: vec!["ticker".into()],
            window_start: "2026-01-01T00:00:00Z".parse().unwrap(),
            cli_version: "test".into(),
        };
        let line = started_line(Path::new("/data/test.duckdb"), &meta, RecordFormat::Duckdb);
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["event"], "record");
        assert_eq!(v["type"], "started");
        assert_eq!(v["tape"], "/data/test.duckdb");
        assert_eq!(v["format"], "duckdb");
        assert_eq!(v["symbols"], serde_json::json!(["BTC/USD", "ETH/USD"]));
        assert_eq!(v["channels"], serde_json::json!(["ticker"]));
    }

    #[test]
    fn dedupes_repeated_channels() {
        let subs = subscriptions(&args(
            &["BTC/USD"],
            &[SubscribableChannel::Trade, SubscribableChannel::Trade],
        ));
        assert_eq!(subs.len(), 1);
    }

    const BOTH: [TapeBackend; 2] = [TapeBackend::Jsonl, TapeBackend::Duckdb];

    #[test]
    fn an_append_to_one_backend_leaves_the_other_behind() {
        assert_eq!(
            left_behind(&BOTH, &[TapeBackend::Jsonl]),
            [TapeBackend::Duckdb]
        );
    }

    #[test]
    fn an_append_to_every_backend_leaves_none_behind() {
        assert!(left_behind(&BOTH, &BOTH).is_empty());
    }

    /// A fresh tape, a stdout-only run, and re-recording a DuckDB-only tape to
    /// JSONL as replay asks all start backends rather than append to one.
    #[test]
    fn a_run_that_extends_no_existing_backend_is_not_an_append() {
        assert!(left_behind(&[], &[TapeBackend::Jsonl]).is_empty());
        assert!(left_behind(&BOTH, &[]).is_empty());
        assert!(left_behind(&[TapeBackend::Duckdb], &[TapeBackend::Jsonl]).is_empty());
    }

    /// The probe and the decision together, on a tape recorded to both
    /// backends.
    #[cfg(feature = "record-duckdb")]
    #[test]
    fn appending_jsonl_to_a_two_backend_tape_leaves_duckdb_behind() {
        let base = tempfile::tempdir().unwrap();
        let jsonl = kraken_recording::resolve(base.path(), "ds", "jsonl");
        std::fs::create_dir_all(jsonl.parent().unwrap()).unwrap();
        std::fs::write(&jsonl, "frame\n").unwrap();
        let meta = RecordingDeclaration {
            source: schema::SOURCE.to_string(),
            symbols: vec!["BTC/USD".into()],
            channels: vec!["ticker".into()],
            window_start: "2026-01-01T00:00:00Z".parse().unwrap(),
            cli_version: "test".into(),
        };
        let duckdb = kraken_recording::resolve(base.path(), "ds", "duckdb");
        drop(kraken_recording::DuckdbSink::open(&duckdb, &meta).unwrap());

        let at_rest = kraken_recording::backends_at_rest(base.path(), "ds");
        assert_eq!(
            left_behind(&at_rest, &[TapeBackend::Jsonl]),
            [TapeBackend::Duckdb]
        );
    }

    #[test]
    fn left_behind_line_names_the_tape_and_the_backends() {
        let line = left_behind_line("ds", &[TapeBackend::Duckdb]);
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["event"], "record");
        assert_eq!(v["type"], "backends_left_behind");
        assert_eq!(v["ref"], "tape:ds");
        assert_eq!(v["backends"], serde_json::json!(["duckdb"]));
    }

    #[test]
    fn tape_name_is_sanitized_to_one_segment() {
        // `--tape` names one file; a traversal attempt is reduced to a single safe
        // path segment so it cannot escape the tape library.
        assert!(!kraken_recording::sanitize_id("../../etc/evil").contains('/'));
    }
}
