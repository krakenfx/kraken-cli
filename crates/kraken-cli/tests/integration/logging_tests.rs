//! Logging/observability contract tests.
//!
//! These lock in the two hard guarantees of the tracing migration:
//! 1. Enabling logging never changes a byte of stdout (the agent/JSON contract
//!    and the `2>/dev/null` invocation pattern must be unaffected).
//! 2. Diagnostics are emitted as structured JSON on stderr, never stdout.
//!
//! `paper status` against a fresh `$HOME` is a deterministic, offline command:
//! it returns a stable "not initialized" JSON validation envelope on stdout and
//! touches no network.
use super::common::{PAPER_FEE_ARGS, fund_paper, kraken, kraken_in, log_fields};
use tempfile::tempdir;

/// Enabling logging must not change a single byte of stdout.
#[test]
fn logging_does_not_change_stdout() {
    let home = tempdir().unwrap();

    let run = |logging: bool| -> Vec<u8> {
        let mut cmd = kraken();
        cmd.env("HOME", home.path())
            .env_remove("RUST_LOG")
            .env_remove("KRAKEN_LOG_FORMAT")
            .args(["paper", "status", "-o", "json"]);
        if logging {
            cmd.env("RUST_LOG", "trace").args(["--log-format", "json"]);
        }
        cmd.output().unwrap().stdout
    };

    let silent = run(false);
    let loud = run(true);

    assert_eq!(
        silent, loud,
        "stdout must be byte-identical whether or not logging is enabled"
    );
    // ...and it is the expected single-line JSON envelope.
    let value: serde_json::Value = serde_json::from_slice(&silent).unwrap();
    assert_eq!(value["error"], "validation");
}

/// Diagnostics go to stderr as NDJSON; stdout stays the clean result envelope.
#[test]
fn json_logs_go_to_stderr_not_stdout() {
    let home = tempdir().unwrap();

    // A non-Kraken URL override (with the danger flag) makes context assembly
    // emit a WARN — a deterministic, offline diagnostic.
    let output = kraken()
        .env("HOME", home.path())
        .env_remove("RUST_LOG")
        .env("KRAKEN_SPOT_URL", "https://example.com")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .args(["paper", "status", "-o", "json", "--log-format", "json"])
        .output()
        .unwrap();

    // stdout: exactly the JSON result envelope (parses as a single object).
    let stdout_value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(stdout_value["error"], "validation");

    // stderr: the first line is a structured WARN log object.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_line = stderr.lines().next().unwrap_or_default();
    let log: serde_json::Value =
        serde_json::from_str(first_line).expect("first stderr line must be a JSON log object");
    assert_eq!(log["level"], "WARN");
    // No credential field ever appears in diagnostics.
    assert!(!stderr.contains("api_secret"));
}

/// Silent by default: with no `RUST_LOG`/`-v`, stderr carries no debug/info
/// noise and stdout is unaffected.
#[test]
fn silent_by_default_no_debug_or_info() {
    let home = tempdir().unwrap();

    let output = kraken()
        .env("HOME", home.path())
        .env_remove("RUST_LOG")
        .env_remove("KRAKEN_LOG_FORMAT")
        .args(["paper", "status", "-o", "json"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("\"level\":\"DEBUG\"") && !stderr.contains("\"level\":\"INFO\""),
        "default verbosity must not emit DEBUG/INFO; stderr was: {stderr}"
    );

    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"], "validation");
}

/// [`kraken_in`] with the default log format, so stderr is JSON lines.
fn kraken_json_logged(home: &tempfile::TempDir) -> assert_cmd::Command {
    let mut cmd = kraken_in(home);
    cmd.env_remove("RUST_LOG").env_remove("KRAKEN_LOG_FORMAT");
    cmd
}

/// The `fields` of every stderr event on `target`, after asserting that each
/// line either stream wrote parses as JSON, as merged `-o json` output must.
fn events_on(out: &std::process::Output, target: &str) -> Vec<serde_json::Value> {
    for (stream, bytes) in [("stdout", &out.stdout), ("stderr", &out.stderr)] {
        for line in String::from_utf8_lossy(bytes).lines() {
            assert!(
                line.trim().is_empty() || serde_json::from_str::<serde_json::Value>(line).is_ok(),
                "{stream} line is not JSON: {line}"
            );
        }
    }
    log_fields(&out.stderr, target)
}

/// Regression: the global paper account note was plain text on stderr.
#[test]
fn bare_paper_trading_notes_the_global_account_in_json_lines() {
    let home = tempdir().unwrap();
    kraken_json_logged(&home)
        .args(["paper", "init"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    let out = kraken_json_logged(&home)
        .args(["paper", "balance", "-o", "json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let notes = events_on(&out, "kraken_app::commands::paper");
    assert_eq!(notes.len(), 1, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(notes[0]["workspace"], "global");
}

/// Regression: a paper `recipe run` printed its driver handoff as text lines.
#[test]
fn a_paper_recipe_run_hands_off_in_json_lines() {
    let home = tempdir().unwrap();
    fund_paper(&home, "playground", "10000");
    let out = kraken_json_logged(&home)
        .args([
            "recipe",
            "run",
            "playground",
            "--from",
            "tape:ghost",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    let handoffs = events_on(&out, "kraken::handoff");
    assert_eq!(
        handoffs.len(),
        1,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(handoffs[0]["driver"], "recipe-playground-dca");
    assert_eq!(handoffs[0]["workspace"], "playground");
    assert_eq!(handoffs[0]["status"], "kraken workspace status");
    assert_eq!(handoffs[0]["real_account"], false);
    // A replay has no live book for the example market order.
    assert!(handoffs[0].get("trade").is_none());
}

/// Regression: the demo printed its watch/trade/stop guidance as text lines.
#[test]
fn the_playground_hands_off_in_json_lines() {
    let home = tempdir().unwrap();
    fund_paper(&home, "playground", "10000");
    let out = kraken_json_logged(&home)
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "1")
        .args(["playground", "--for", "1s", "-o", "json"])
        .output()
        .unwrap();
    let handoffs = events_on(&out, "kraken::handoff");
    assert_eq!(
        handoffs.len(),
        1,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(handoffs[0]["workspace"], "playground");
    assert_eq!(handoffs[0]["status"], "kraken workspace status");
}

/// The handoff target is kept on, like the real-money one.
#[test]
fn a_narrow_rust_log_keeps_the_handoff() {
    let home = tempdir().unwrap();
    fund_paper(&home, "playground", "10000");
    let out = kraken_json_logged(&home)
        .env("RUST_LOG", "off")
        .args([
            "recipe",
            "run",
            "playground",
            "--from",
            "tape:ghost",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(events_on(&out, "kraken::handoff").len(), 1);
}
