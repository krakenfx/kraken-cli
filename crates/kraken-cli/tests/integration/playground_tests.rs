//! End-to-end CLI wiring tests for the bare `kraken playground` demo: one
//! command that composes existing primitives — use the configured
//! `playground` paper workspace, print how to watch, start a recorded run.
//! No new state, no engine; these tests pin the composition's contract.

use super::common::{config_dir_in, fund_paper, kraken, kraken_in, log_fields};
use predicates::prelude::*;

#[test]
fn bare_playground_parses_without_a_subcommand() {
    kraken()
        .args(["playground", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--symbols"))
        .stdout(predicate::str::contains("--template"))
        .stdout(predicate::str::contains("--for"));
}

#[test]
fn demo_requires_a_funded_workspace_and_keeps_its_terms() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["playground", "-o", "json"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("kraken paper init playground"))
        .stdout(predicate::str::contains("--fee-rate <rate>"))
        .stdout(predicate::str::contains("--maker-fee-rate <rate>"))
        .stdout(predicate::str::contains("--taker-fee-rate <rate>"))
        .stdout(predicate::str::contains("--fee-rates-from <PAIR>"));
    let dir = config_dir_in(&home).join("workspaces/playground");
    assert!(!dir.join("workspace.json").exists());

    fund_paper(&home, "playground", "1234");
    let original = std::fs::read(dir.join("workspace.json")).unwrap();
    kraken_in(&home)
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "1")
        .args(["playground", "--for", "1s", "-o", "json"])
        .assert()
        .stdout(predicate::str::contains("session_stopped"));
    assert_eq!(std::fs::read(dir.join("workspace.json")).unwrap(), original);
}

/// Agents and scripts pipe stdout.
#[test]
fn a_piped_demo_prints_no_star_line_and_keeps_it_for_later() {
    let home = tempfile::tempdir().unwrap();
    fund_paper(&home, "playground", "1234");
    kraken_in(&home)
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "1")
        .args(["playground", "--for", "1s"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Star us").not());
    assert!(!config_dir_in(&home).join("star-line-shown").exists());
}

/// A live-mode manifest under the demo's name refuses at provision — the demo
/// must never adopt an account whose fills could be real. (Named live
/// workspaces are contract-accepted on disk but runtime-refused.)
#[test]
fn demo_refuses_a_live_mode_playground_workspace() {
    let home = tempfile::tempdir().unwrap();
    let dir = config_dir_in(&home).join("workspaces").join("playground");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("workspace.json"),
        serde_json::json!({
            "workspace_version": "1.0",
            "cli_version": "0.0.0-test",
            "name": "playground",
            "capital": "10000",
            "currency": "USD",
            "mode": "live",
            "fee_rate": "0.0026",
            "slippage_rate": "0",
            "created_at": "2026-01-01T00:00:00Z",
        })
        .to_string(),
    )
    .unwrap();

    kraken_in(&home)
        .args(["playground", "-o", "json"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("simulated fills only"));
}

/// An inline command writes its own output. It used to end JSON mode with an
/// empty `{}` receipt, a last value an agent would read as the result.
#[test]
fn an_inline_command_in_json_mode_prints_no_empty_receipt() {
    let home = tempfile::tempdir().unwrap();
    fund_paper(&home, "playground", "10000");
    let out = kraken_in(&home)
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "1")
        .args([
            "playground",
            "--symbols",
            "ETH/USD",
            "--for",
            "1s",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Without the final record the command never reached its receipt, and the
    // check below would pass on nothing.
    assert!(
        stdout.contains(r#""type":"session_stopped""#),
        "the session did not run to its end: {stdout}"
    );
    assert!(
        !stdout.lines().any(|line| line.trim() == "{}"),
        "empty receipt on stdout: {stdout}"
    );
}

/// The trade example names the first `--symbols` pair — guidance pointing at
/// an unrecorded pair would leave the window without marks to score it by.
#[test]
fn the_demo_handoff_names_the_recorded_symbol() {
    let home = tempfile::tempdir().unwrap();
    fund_paper(&home, "playground", "10000");
    let out = kraken_in(&home)
        .env_remove("KRAKEN_LOG_FORMAT")
        .env_remove("RUST_LOG")
        .env("KRAKEN_WS_PUBLIC_URL", "wss://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "1")
        // Nothing here reads the exit status, so `--for` bounds the window and
        // the process exits on its own — no dependence on the harness reaper.
        .args([
            "playground",
            "--symbols",
            "ETH/USD",
            "--for",
            "1s",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let handoffs = log_fields(&out.stderr, "kraken::handoff");
    assert_eq!(handoffs.len(), 1, "{stderr}");
    let handoff = &handoffs[0];
    assert_eq!(handoff["workspace"], "playground");
    assert_eq!(handoff["watch"], "kraken session show");
    assert_eq!(handoff["stop"], "kraken session stop");
    assert!(
        handoff["trade"]
            .as_str()
            .is_some_and(|trade| trade.starts_with("kraken order buy ETH/USD")),
        "{stderr}"
    );
}
