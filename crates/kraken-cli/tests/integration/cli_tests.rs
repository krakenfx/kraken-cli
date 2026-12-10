use super::common::{PAPER_FEE_ARGS, config_dir_in, kraken_in};
use assert_cmd::Command;
use kraken_paper::spot::{AccountEvent, CommandOutcome};
use predicates::prelude::*;
use std::fs;

const FUTURES_PAPER_INIT: [&str; 5] = ["futures", "paper", "init", "--fee-rate", "0.0007"];
const OFFLINE_REST_URL: &str = "https://127.0.0.1:9/";

fn kraken() -> Command {
    let mut cmd = super::common::kraken();
    // Hermetic by default: the retired `KRAKEN_SESSION` is scrubbed for one
    // release as defense against stale developer environments (the binary
    // now ignores it, but a set value in CI logs would mislead debugging).
    cmd.env_remove("KRAKEN_SESSION");
    cmd
}

/// [`kraken_in`] with REST pointed at a dead local port, so best-effort
/// mark-to-market paths (paper status, reconcile) fail fast without ever
/// opening a live socket.
fn kraken_offline_in(home: &tempfile::TempDir) -> Command {
    let mut cmd = kraken_in(home);
    cmd.env("KRAKEN_SPOT_URL", OFFLINE_REST_URL)
        .env("KRAKEN_FUTURES_URL", OFFLINE_REST_URL)
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        .env("NO_PROXY", "127.0.0.1")
        .env_remove("no_proxy")
        .env_remove("KRAKEN_WS_PUBLIC_URL")
        .env_remove("KRAKEN_WS_AUTH_URL")
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .env_remove("KRAKEN_FUTURES_API_KEY")
        .env_remove("KRAKEN_FUTURES_API_SECRET");
    cmd
}

// --- URL override rejection tests ---

#[test]
fn env_var_rejects_http_spot_url() {
    kraken()
        .env("KRAKEN_SPOT_URL", "http://api.kraken.com")
        .env_remove("KRAKEN_FUTURES_URL")
        .env_remove("KRAKEN_WS_PUBLIC_URL")
        .env_remove("KRAKEN_WS_AUTH_URL")
        .args(["status"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Insecure").or(predicate::str::contains("rejected")));
}

#[test]
fn env_var_rejects_http_futures_url() {
    kraken()
        .env("KRAKEN_FUTURES_URL", "http://futures.kraken.com")
        .env_remove("KRAKEN_SPOT_URL")
        .env_remove("KRAKEN_WS_PUBLIC_URL")
        .env_remove("KRAKEN_WS_AUTH_URL")
        .args(["futures", "instruments"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Insecure").or(predicate::str::contains("rejected")));
}

#[test]
fn env_var_rejects_ws_public_url() {
    kraken()
        .env("KRAKEN_WS_PUBLIC_URL", "ws://ws.kraken.com/v2")
        .env_remove("KRAKEN_SPOT_URL")
        .env_remove("KRAKEN_FUTURES_URL")
        .env_remove("KRAKEN_WS_AUTH_URL")
        .args(["status"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Insecure").or(predicate::str::contains("rejected")));
}

#[test]
fn env_var_rejects_ws_auth_url() {
    kraken()
        .env("KRAKEN_WS_AUTH_URL", "ws://ws-auth.kraken.com/v2")
        .env_remove("KRAKEN_SPOT_URL")
        .env_remove("KRAKEN_FUTURES_URL")
        .env_remove("KRAKEN_WS_PUBLIC_URL")
        .args(["status"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Insecure").or(predicate::str::contains("rejected")));
}

#[test]
fn env_var_spot_url_override_used() {
    let home = tempfile::tempdir().unwrap();
    kraken_offline_in(&home)
        .env("KRAKEN_SPOT_URL", "https://127.0.0.1:9/override-test-spot")
        .args(["status", "-v"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "https://127.0.0.1:9/override-test-spot/0/public/SystemStatus",
        ));
}

#[test]
fn env_var_futures_url_override_used() {
    let home = tempfile::tempdir().unwrap();
    kraken_offline_in(&home)
        .env(
            "KRAKEN_FUTURES_URL",
            "https://127.0.0.1:9/override-test-futures",
        )
        .args(["futures", "instruments", "-v"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "https://127.0.0.1:9/override-test-futures/instruments",
        ));
}

#[test]
fn paper_commands_work_after_failed_auth() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args(["balance"])
        .assert()
        .failure();

    kraken_in(&home)
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success()
        .stdout(predicate::str::contains("w1"));

    kraken_in(&home)
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args(["paper", "balance", "w1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("USD"));
}

#[test]
fn paper_market_sell_fails_gracefully_without_network() {
    let home = tempfile::tempdir().unwrap();
    let ws_dir = config_dir_in(&home).join("workspaces").join("w1");
    fs::create_dir_all(&ws_dir).unwrap();
    fs::write(
        ws_dir.join("workspace.json"),
        r#"{"workspace_version":"1.0","cli_version":"0.0.0-test","name":"w1","capital":"5000.0","currency":"USD","mode":"paper","fee_rate":"0.0026","slippage_rate":"0.0","created_at":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();

    // A hand-written account journal with BTC holdings — also pins the on-disk
    // wire format: any drift in the record envelope or event shapes breaks
    // this fixture loudly.
    let log = concat!(
        r#"{"v":1,"ts":"2026-01-01T00:00:00+00:00","origin":"cli","event":"initialized","balance":"5000.0","currency":"USD","fee_rate":"0.0026","slippage_rate":"0.0"}"#,
        "\n",
        r#"{"v":1,"ts":"2026-01-02T00:00:00+00:00","origin":"cli","event":"order_filled","trade":{"id":"PAPER-00002","order_id":"PAPER-00001","pair":"BTCUSD","base":"BTC","quote":"USD","side":"buy","volume":"1.0","price":"4000.0","fee":"10.4","cost":"4000.0","filled_at":"2026-01-02T00:00:00+00:00"}}"#,
        "\n"
    );
    let journal = ws_dir.join("journal.jsonl");
    fs::write(&journal, log).unwrap();

    // Funded holdings let the market sell reach the price fetch.
    kraken_offline_in(&home)
        .args(["--workspace", "w1", "paper", "sell", "BTCUSD", "0.05"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(OFFLINE_REST_URL));
    let saved = fs::read_to_string(journal).unwrap();
    let events: Vec<AccountEvent> = saved
        .strip_prefix(log)
        .expect("the seeded journal remains intact")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [
        AccountEvent::OrderRejected(rejection),
        AccountEvent::Command(command),
    ] = events.as_slice()
    else {
        panic!("expected only rejection and command audit entries, got {events:?}");
    };
    assert_eq!(rejection.category, "network");
    assert!(matches!(&command.outcome, CommandOutcome::Err { category } if category == "network"));
}

#[test]
fn paper_init_state_lives_under_the_workspaces_tree() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();

    let ws = config_dir_in(&home).join("workspaces").join("w1");
    assert!(
        ws.join("workspace.json").exists(),
        "init must write the workspace manifest at {ws:?}"
    );
    assert!(
        ws.join("journal.jsonl").exists(),
        "init must seed the workspace journal at {ws:?}"
    );

    // The retired flat spot account and the pre-workspace layouts must not
    // reappear (paper/ itself may exist later, but only for futures state).
    for legacy in ["paper/events.jsonl", "paper/state.json", "paper.json"] {
        assert!(
            !config_dir_in(&home).join(legacy).exists(),
            "legacy state file must not exist after fresh init: {legacy}"
        );
    }
}

#[test]
fn paper_init_custom_balance_and_currency() {
    let home = tempfile::tempdir().unwrap();
    // `--balance` survives as an alias of `--capital`.
    kraken_in(&home)
        .args([
            "paper",
            "init",
            "w1",
            "--balance",
            "5000",
            "--currency",
            "EUR",
        ])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success()
        .stdout(predicate::str::contains("5000"))
        .stdout(predicate::str::contains("EUR"));
}

#[test]
fn paper_init_json_output_parsed() {
    // The JSON output is the WorkspaceManifest verbatim; money fields are
    // Decimal strings, never floats.
    let home = tempfile::tempdir().unwrap();
    let output = kraken_in(&home)
        .args(["paper", "init", "w1", "--output", "json"])
        .args(PAPER_FEE_ARGS)
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("output must be valid JSON");
    assert_eq!(json["workspace_version"], "1.0");
    assert_eq!(json["name"], "w1");
    assert_eq!(json["mode"], "paper");
    assert_eq!(json["capital"], "10000");
    assert_eq!(json["currency"], "USD");
    assert_eq!(json["maker_fee_rate"], "0.0012");
    assert_eq!(json["taker_fee_rate"], "0.0025");
    assert!(json.get("fee_rate").is_none(), "one rate per role");
    assert_eq!(json["slippage_rate"], "0");
}

#[test]
fn paper_reset_returns_to_manifest_capital() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1", "--capital", "10000"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    // Reset is destructive-confirmed; `--yes` stands in for the prompt.
    let output = kraken_in(&home)
        .args(["--yes", "paper", "reset", "w1", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("output must be valid JSON");
    assert_eq!(json["group"], "workspace");
    assert_eq!(json["type"], "reset");
    assert_eq!(json["workspace"], "w1");
    assert_eq!(json["capital"], "10000");
    assert_eq!(json["currency"], "USD");
}

#[test]
fn paper_orders_shows_empty_table() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    kraken_in(&home)
        .args(["--workspace", "w1", "paper", "orders"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[PAPER]"))
        .stdout(predicate::str::contains("No open orders"));
}

#[test]
fn paper_cancel_all_without_orders() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    kraken_in(&home)
        .args(["--workspace", "w1", "paper", "cancel-all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[PAPER]"));
}

#[test]
fn paper_cancel_nonexistent_order_fails() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    kraken_in(&home)
        .args(["--workspace", "w1", "paper", "cancel", "PAPER-99999"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}

#[test]
fn bare_paper_status_targets_the_unfunded_global_account() {
    // With no workspace in scope, status addresses the
    // global paper account; before any init that account does not exist.
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "status"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Workspace 'global' not found"));
}

#[test]
fn paper_market_buy_fails_gracefully_with_error_message() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    kraken_offline_in(&home)
        .args(["--workspace", "w1", "paper", "buy", "BTCUSD", "0.1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Error"));
}

#[test]
fn paper_status_json_output_parsed() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    let output = kraken_offline_in(&home)
        .args(["paper", "status", "w1", "--output", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("output must be valid JSON");
    assert_eq!(json["mode"], "paper");
    assert_eq!(json["workspace"], "w1");
    assert!(json["valuation_complete"].is_boolean());
    // Flat role keys and string rates, as the CHANGELOG promises agents.
    assert_eq!(json["maker_fee_rate"], "0.0012");
    assert_eq!(json["taker_fee_rate"], "0.0025");
    assert!(json["slippage_rate"].is_string(), "{json}");
    assert!(json.get("fee_rate").is_none(), "one rate per role");
}

#[test]
fn futures_paper_init_json_output_parsed() {
    let dir = tempfile::tempdir().unwrap();
    let output = kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "init", "--output", "json"])
        .args(["--fee-rate", "0.0007"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("output must be valid JSON");
    assert_eq!(json["mode"], "futures_paper");
    assert_eq!(json["starting_collateral"], 10000.0);
}

#[test]
fn futures_paper_init_custom_balance_and_currency() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args([
            "futures",
            "paper",
            "init",
            "--balance",
            "50000",
            "--currency",
            "EUR",
        ])
        .args(["--fee-rate", "0.0007"])
        .assert()
        .success()
        .stdout(predicate::str::contains("50000"))
        .stdout(predicate::str::contains("EUR"));
}

#[test]
fn futures_paper_init_prevents_double_init() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("already initialized"));
}

#[test]
fn futures_paper_init_without_a_fee_leaves_the_account_uninitialized() {
    let dir = tempfile::tempdir().unwrap();
    kraken_in(&dir)
        .args(["futures", "paper", "init"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--fee-rate"));
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "balance"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not initialized"));
}

#[test]
fn futures_paper_status_table_labeled() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"));
}

#[test]
fn futures_paper_status_json_output_parsed() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    let output = kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "status", "--output", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("output must be valid JSON");
    assert_eq!(json["mode"], "futures_paper");
    assert!(json["starting_collateral"].is_number());
    assert!(json["collateral"].is_number());
    assert!(json["equity"].is_number());
    assert!(json["currency"].is_string());
}

#[test]
fn futures_paper_history_table_labeled() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "history"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FP]"));
}

#[test]
fn futures_paper_reset_keeps_the_fee_rate() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "reset"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"))
        .stdout(predicate::str::contains("reset"))
        .stdout(predicate::str::contains("0.0700%"));
}

#[test]
fn futures_paper_orders_shows_empty_table() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "orders"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FP]"));
}

#[test]
fn futures_paper_cancel_all_without_orders() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "cancel-all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"));
}

#[test]
fn futures_paper_cancel_nonexistent_order_fails() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "cancel", "--order-id", "FP-99999"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("order FP-99999 is not open"));
}

#[test]
fn futures_paper_positions_empty() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "positions"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FP]"));
}

#[test]
fn futures_paper_fills_empty() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "fills"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FP]"));
}

#[test]
fn futures_paper_leverage_shows_empty() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "leverage"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FP]"));
}

#[test]
fn futures_paper_set_leverage_works() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args(["futures", "paper", "set-leverage", "PF_XBTUSD", "10"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"))
        .stdout(predicate::str::contains("PF_XBTUSD"))
        .stdout(predicate::str::contains("10"));
}

#[test]
fn futures_paper_commands_work_after_failed_auth() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args(["balance"])
        .assert()
        .failure();

    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"));

    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args(["futures", "paper", "balance"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"));
}

#[test]
fn futures_paper_state_isolated_from_spot() {
    let home = tempfile::tempdir().unwrap();

    kraken_in(&home)
        .args(["paper", "init", "w1"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();

    kraken_in(&home).args(FUTURES_PAPER_INIT).assert().success();

    kraken_in(&home)
        .args(["paper", "balance", "w1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("USD"));

    kraken_in(&home)
        .args(["futures", "paper", "balance"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[FUTURES PAPER]"));

    // Futures keeps its flat paper/ state file; the spot account lives in the
    // workspace tree, so the retired flat spot journal must not reappear.
    let cfg = config_dir_in(&home);
    assert!(cfg.join("paper/futures_state.json").exists());
    assert!(!cfg.join("paper/events.jsonl").exists());
}

#[test]
fn futures_paper_buy_fails_gracefully_without_network() {
    let home = tempfile::tempdir().unwrap();
    kraken_offline_in(&home)
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();

    kraken_offline_in(&home)
        .args([
            "futures",
            "paper",
            "buy",
            "PF_XBTUSD",
            "1",
            "--type",
            "market",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(OFFLINE_REST_URL));
}

#[test]
fn futures_paper_buy_rejects_reserved_symbol_chars() {
    let dir = tempfile::tempdir().unwrap();
    kraken()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join(".config"))
        .args([
            "futures",
            "paper",
            "buy",
            "PF_XBT/USD",
            "1",
            "--type",
            "market",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "'PF_XBT/USD' is not a futures symbol",
        ));
}

#[test]
fn futures_paper_sell_fails_gracefully_without_network() {
    let home = tempfile::tempdir().unwrap();
    kraken_offline_in(&home)
        .args(FUTURES_PAPER_INIT)
        .assert()
        .success();

    kraken_offline_in(&home)
        .args([
            "futures",
            "paper",
            "sell",
            "PF_XBTUSD",
            "1",
            "--type",
            "market",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(OFFLINE_REST_URL));
}

// --- event-sourced account log ---

/// The acceptance flow, fully offline: init, a resting limit buy, a
/// cancel, and a rejected order against a workspace must reconstruct the full
/// ordered lifecycle from the workspace's `journal.jsonl` alone.
#[test]
fn account_log_reconstructs_order_lifecycle_in_order() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        // Reconcile's price fetch must fail fast and gracefully offline.
        let mut cmd = kraken_offline_in(&home);
        cmd.args(args);
        cmd
    };

    run(&["paper", "init", "w1", "--capital", "10000"])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    run(&[
        "--workspace",
        "w1",
        "paper",
        "buy",
        "BTCUSD",
        "0.1",
        "--type",
        "limit",
        "--price",
        "1.0",
    ])
    .assert()
    .success();
    run(&["--workspace", "w1", "paper", "cancel", "PAPER-00001"])
        .assert()
        .success();
    // Oversized reserve -> engine rejection, recorded on the log.
    run(&[
        "--workspace",
        "w1",
        "paper",
        "buy",
        "BTCUSD",
        "1000000",
        "--type",
        "limit",
        "--price",
        "1.0",
    ])
    .assert()
    .failure();

    let log_path = config_dir_in(&home)
        .join("workspaces")
        .join("w1")
        .join("journal.jsonl");
    let records: Vec<serde_json::Value> = fs::read_to_string(&log_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    let events: Vec<&str> = records
        .iter()
        .map(|r| r["event"].as_str().unwrap())
        .collect();
    // Init (workspace create) seeds only the capital epoch — it is account
    // provisioning, not a trade command, so it writes no command audit entry.
    assert_eq!(
        events,
        [
            "initialized",
            "order_submitted",
            "command",
            "order_cancelled",
            "command",
            "order_rejected",
            "command",
        ],
        "full log: {records:#?}"
    );

    // The lifecycle joins by order id, and the cancel's timestamp is the
    // record's own — the information the snapshot could never hold.
    assert_eq!(records[1]["order"]["id"], "PAPER-00001");
    assert_eq!(records[3]["order"]["id"], "PAPER-00001");
    assert!(records[3]["ts"].as_str().unwrap() >= records[1]["ts"].as_str().unwrap());
    assert_eq!(records[5]["category"], "validation");
    assert_eq!(records[6]["outcome"]["result"], "err");
    // Command audit entries carry origin and post-command balances.
    assert_eq!(records[2]["origin"], "cli");
    assert_eq!(records[2]["balances"]["USD"], 10000.0);
}

#[test]
fn ws_symbol_channels_require_at_least_one_pair() {
    // An empty pairs list used to open a socket that subscribed to nothing and
    // idled forever (the server answers with silence, not a rejection); the
    // parser now refuses it up front. `instrument` stays pair-less by design:
    // whole catalogue.
    for channel in ["ticker", "trades", "book", "ohlc", "level3"] {
        kraken()
            .args(["ws", channel])
            .assert()
            .failure()
            .code(2)
            .stderr(predicate::str::contains("PAIRS"));
    }
    // With -o json the same refusal keeps the machine contract: a validation
    // envelope on stdout, still exit 2.
    kraken()
        .args(["ws", "ticker", "-o", "json"])
        .assert()
        .code(2)
        .stdout(predicate::str::contains(r#""error":"validation""#));
}

#[test]
fn subcommands_that_became_binaries_point_to_the_binary() {
    // 0.4.1 served MCP as `kraken mcp` and the REPL as `kraken shell`, so old
    // client configs and habits still run them.
    for (old, binary) in [("mcp", "`kraken-mcp`"), ("shell", "`kraken-shell`")] {
        kraken()
            .arg(old)
            .assert()
            .code(2)
            .stderr(predicate::str::contains(binary));
        let out = kraken()
            .args([old, "-o", "json"])
            .assert()
            .code(2)
            .get_output()
            .stdout
            .clone();
        let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(envelope["error"], "validation");
        assert!(envelope["message"].as_str().unwrap().contains(binary));
    }
}

#[test]
fn a_bad_ws_add_order_side_lists_the_sides_under_json() {
    // It said only "Matching variant not found".
    kraken()
        .args([
            "ws",
            "add-order",
            "--order-type",
            "limit",
            "--side",
            "bogus",
            "--symbol",
            "BTC/USD",
            "-o",
            "json",
        ])
        .assert()
        .code(2)
        .stdout(predicate::str::contains(r#""error":"validation""#))
        .stdout(predicate::str::contains("[possible values: buy, sell]"));
}

#[test]
fn fees_flag_values_parse_in_any_letter_case() {
    // Deriving `ValueEnum` made them exact-match; main accepted `BUY`.
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .args([
            "fees",
            "BTC/USD",
            "--volume",
            "1",
            "--side",
            "BUY",
            "--fee-currency",
            "QUOTE",
            "-o",
            "json",
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains(r#""error":"auth""#));
}

#[test]
fn bare_kraken_under_json_output_is_a_validation_error() {
    // It printed the text help and exited 0: a success no JSON parser can read.
    let out = kraken()
        .args(["-o", "json"])
        .assert()
        .code(2)
        .stderr("")
        .get_output()
        .stdout
        .clone();
    let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["error"], "validation");
}

#[test]
fn bare_kraken_without_json_output_still_prints_help() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage: kraken"));
}

#[test]
fn auth_set_refuses_a_secret_the_signer_cannot_decode() {
    // It used to store it, and the first signed command failed on the decode.
    let home = tempfile::tempdir().unwrap();
    let out = kraken_in(&home)
        .args([
            "auth",
            "set",
            "--api-key",
            "k",
            "--api-secret",
            "not base64 !!",
            "-o",
            "json",
        ])
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();
    let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["error"], "validation");
    assert!(!config_dir_in(&home).join("config.toml").exists());
}

#[test]
fn auth_set_refuses_a_futures_secret_the_signer_cannot_decode() {
    // Futures signing decodes its secret the same way, and the valid Spot key
    // must not be saved on its own either.
    let home = tempfile::tempdir().unwrap();
    let out = kraken_in(&home)
        .args([
            "auth",
            "set",
            "--api-key",
            "k",
            "--api-secret",
            "c2VjcmV0",
            "--futures-api-key",
            "fk",
            "--futures-api-secret",
            "not base64 !!",
            "-o",
            "json",
        ])
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();
    let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["error"], "validation");
    assert!(!config_dir_in(&home).join("config.toml").exists());
}

#[test]
fn setup_without_a_terminal_returns_only_a_json_error_with_the_fix() {
    // An agent runs `setup` with no TTY: it used to print the banner to stdout
    // ahead of dialoguer's raw "not a terminal" error, breaking the JSON-only
    // stdout contract.
    let home = tempfile::tempdir().unwrap();
    let out = kraken_in(&home)
        .args(["setup", "-o", "json"])
        .write_stdin("")
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();
    let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["error"], "validation");
    assert!(
        envelope["message"]
            .as_str()
            .unwrap()
            .contains("KRAKEN_API_KEY")
    );
    assert!(!config_dir_in(&home).join("config.toml").exists());
}

/// A pipeline can never answer the prompt, so the refusal names the flag that
/// answers it.
#[test]
fn a_confirming_command_without_a_terminal_names_the_yes_flag() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args([
            "workspace",
            "create",
            "w1",
            "--capital",
            "1000",
            "--mode",
            "paper",
        ])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    let out = kraken_in(&home)
        .args(["workspace", "reset", "w1", "-o", "json"])
        .write_stdin("")
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();
    let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["error"], "validation");
    assert!(
        envelope["message"].as_str().unwrap().contains("--yes"),
        "{envelope}"
    );
}

#[test]
fn env_var_rejects_zero_ws_reconnect_base() {
    // Zero is the fixed point of the multiplicative backoff (0*2=0): the schedule
    // would never escalate and a down venue would be dialed in a hot loop.
    kraken()
        .env("KRAKEN_WS_RECONNECT_BASE_MS", "0")
        .args(["ws", "ticker", "BTC/USD"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains("1.."));
}

/// Runs `args` with `-o json` and returns the envelope of a usage error.
fn usage_error(args: &[&str]) -> serde_json::Value {
    let out = kraken()
        .args(args)
        .args(["-o", "json"])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let envelope: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["error"], "validation", "{args:?}: {envelope}");
    envelope
}

#[test]
fn usage_errors_follow_the_bundled_output_option() {
    for argv in [
        &["-vo", "json", "tape", "list", "--unexpected"][..],
        &["tape", "list", "--unexpected", "-vo=json"],
        &["tape", "list", "--unexpected", "-vojson"],
    ] {
        let home = tempfile::tempdir().unwrap();
        let output = kraken_in(&home)
            .args(argv)
            .assert()
            .code(2)
            .stderr(predicate::str::is_empty())
            .get_output()
            .stdout
            .clone();
        let error: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(error["error"], "validation");
    }
}

/// Clap binds `-o` as `--price`'s value, so no JSON was requested; the plain
/// usage error still names the stray `json`.
#[test]
fn output_taken_as_a_price_value_names_json_as_unexpected() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args(["order", "buy", "BTCUSD", "0.001", "--price", "-o", "json"])
        .assert()
        .code(2)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("unexpected argument 'json' found"));
}

/// Regression: with no txid, `query-orders` sent a request Kraken refused.
#[test]
fn query_orders_without_a_txid_is_a_usage_error() {
    usage_error(&["query-orders"]);
}

/// Regression: `--amount .1` reached Kraken unchecked.
#[test]
fn deposit_addresses_amount_takes_the_amount_grammar() {
    for amount in [".1", "0_1", "1e-1"] {
        usage_error(&["deposit", "addresses", "BTC", "Bitcoin", "--amount", amount]);
    }
}

/// Regression: an interval outside Kraken's set reached Kraken, which answered
/// `EGeneral:Invalid arguments`.
#[test]
fn ohlc_interval_outside_krakens_set_is_a_usage_error() {
    usage_error(&["ohlc", "BTC/USD", "--interval", "7"]);
}

/// Regression: `--since abc` was sent, and Kraken ignored it.
#[test]
fn ohlc_since_that_is_not_a_timestamp_is_a_usage_error() {
    usage_error(&["ohlc", "BTC/USD", "--since", "abc"]);
}

/// Regression: 0 and 501 were sent although the help says at most 500.
#[test]
fn orderbook_count_outside_one_to_500_is_a_usage_error() {
    for count in ["0", "501"] {
        usage_error(&["orderbook", "BTC/USD", "--count", count]);
    }
}

/// Regression: an unknown ledger type reached the key check and the venue.
#[test]
fn ledgers_type_outside_krakens_types_is_a_usage_error() {
    usage_error(&["ledgers", "--type", "qa"]);
}

/// Regression: `--template nope` started a session labelled `nope`.
#[test]
fn playground_with_an_unknown_template_is_a_usage_error() {
    usage_error(&["playground", "--template", "nope", "--for", "5s"]);
}

/// Regression: the help offered instrument, executions, balances and level3,
/// which both commands then refuse.
#[test]
fn record_and_session_start_help_lists_only_recordable_channels() {
    for command in [&["record"][..], &["session", "start"]] {
        let out = kraken()
            .args(command)
            .arg("--help")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let help = String::from_utf8(out).unwrap();
        assert!(
            help.contains("[possible values: ticker, trade, book, ohlc]"),
            "{command:?}: {help}"
        );
    }
}

/// Regression: the `--snapshot` text and the options note named instrument,
/// balances, executions and their options, which neither command records.
#[test]
fn record_and_session_start_help_names_no_unrecordable_option() {
    for command in [&["record"][..], &["session", "start"]] {
        let out = kraken()
            .args(command)
            .arg("--help")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let help = String::from_utf8(out).unwrap();
        for leftover in [
            "instrument",
            "balances",
            "executions",
            "--snap-trades",
            "--snap-orders",
            "--order-status",
            "--ratecounter",
            "--rebased",
            "--users",
        ] {
            assert!(
                !help.contains(leftover),
                "{command:?} offers {leftover}: {help}"
            );
        }
        assert!(
            help.contains("snapshot on subscribe (ticker, trade, book, ohlc)"),
            "{command:?}: {help}"
        );
    }
}
