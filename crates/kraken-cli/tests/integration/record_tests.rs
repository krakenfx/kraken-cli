//! End-to-end CLI wiring tests for `kraken record`.
//!
//! These run the real binary and assert the command parses and validates
//! correctly. Validation runs before any socket or file is touched, so no
//! live/mock server is needed. The capture-and-read path (frames -> DuckDB ->
//! read back) is covered deterministically by the in-crate sink/pipeline tests,
//! which can drive the typed sink without a network.

use super::common::{config_dir_in, kraken, kraken_process_in};
use predicates::prelude::*;

#[test]
fn record_ignores_the_active_workspace_and_writes_the_global_library() {
    // Market memory is global: even inside a workspace, record opens its sinks
    // under the flat tapes/ dir. Sinks open before the socket connects,
    // so the layout is observable while the recorder retries the refused
    // endpoint — the test reaps it before it spends its reconnect budget.
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(config_dir_in(&home).join("workspaces").join("w1")).unwrap();

    let mut recorder = kraken_process_in(&home)
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "1")
        .args([
            "--workspace",
            "w1",
            "record",
            "--symbols",
            "BTC/USD",
            "--channels",
            "ticker",
            "--to",
            "jsonl",
            "-o",
            "json",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let global_tape = config_dir_in(&home).join("tapes").join("default.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !global_tape.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    // Kill may race a crash-exit; wait() reaps either way.
    let _ = recorder.kill();
    recorder.wait().unwrap();

    assert!(
        global_tape.exists(),
        "the tape must land in the global library"
    );
    assert!(
        !config_dir_in(&home)
            .join("workspaces")
            .join("w1")
            .join("tapes")
            .exists(),
        "the workspace tree must not grow a tapes dir"
    );
}

#[test]
fn record_only_non_recordable_channels_is_rejected_as_validation() {
    // `executions` is an account feed record doesn't capture, so with no recordable
    // channel alongside it the command's validation rejects the invocation with a
    // JSON envelope on stdout (before any socket).
    kraken()
        .args([
            "record",
            "--symbols",
            "BTC/USD",
            "--channels",
            "executions",
            "-o",
            "json",
        ])
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"error\":\"validation\""));
}

#[test]
fn record_without_channels_is_rejected_as_validation() {
    kraken()
        .args(["record", "--symbols", "BTC/USD", "-o", "json"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"error\":\"validation\""));
}

#[test]
fn record_unknown_backend_is_rejected_at_parse_time() {
    // `--to bogus` is not a `RecordFormat` value, so clap rejects it during
    // argument parsing (exit code 2, usage error on stderr).
    kraken()
        .args([
            "record",
            "--symbols",
            "BTC/USD",
            "--channels",
            "trades",
            "--to",
            "bogus",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value 'bogus'"));
}

/// A tape recorded to both backends and appended with one: `record` names the
/// other before its `started` line. Gated: the default build writes no DuckDB.
#[cfg(feature = "record-duckdb")]
#[test]
fn an_append_to_one_backend_names_the_other_before_started() {
    use std::io::{BufRead, BufReader};

    let home = tempfile::tempdir().unwrap();
    let tapes = config_dir_in(&home).join("tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    // The JSONL backend only has to hold data: this run opens DuckDB alone.
    std::fs::write(tapes.join("default.jsonl"), "frame\n").unwrap();
    let meta = kraken_recording::RecordingDeclaration {
        source: kraken_recording::schema::SOURCE.to_string(),
        symbols: vec!["BTC/USD".into()],
        channels: vec!["ticker".into()],
        window_start: "2026-01-01T00:00:00Z".parse().unwrap(),
        cli_version: "test".into(),
    };
    drop(kraken_recording::DuckdbSink::open(&tapes.join("default.duckdb"), &meta).unwrap());

    let mut recorder = kraken_process_in(&home)
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .args([
            "record",
            "--symbols",
            "BTC/USD",
            "--channels",
            "ticker",
            "--to",
            "duckdb",
            "-o",
            "json",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Lifecycle lines print before the socket opens, so read up to `started`.
    let mut lines = Vec::new();
    for line in BufReader::new(recorder.stderr.take().unwrap()).lines() {
        let line = line.unwrap();
        let started = line.contains(r#""type":"started""#);
        lines.push(line);
        if started {
            break;
        }
    }
    // Kill may race a crash-exit; wait() reaps either way.
    let _ = recorder.kill();
    recorder.wait().unwrap();

    let notices: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(r#""type":"backends_left_behind""#))
        .collect();
    assert_eq!(notices.len(), 1, "{lines:#?}");
    let notice: serde_json::Value = serde_json::from_str(notices[0]).unwrap();
    assert_eq!(notice["ref"], "tape:default");
    assert_eq!(notice["backends"], serde_json::json!(["jsonl"]));
    assert!(
        lines
            .last()
            .is_some_and(|line| line.contains(r#""type":"started""#)),
        "record must reach `started`, so the notice above came first: {lines:#?}"
    );
}
