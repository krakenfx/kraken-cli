//! The live allocation gate through the real binary, offline: the CLI's
//! https-only rule keeps a plain-http mock venue out of reach here, so these
//! tests pin the wiring end to end without a venue — the full gate behaviour
//! against a mock venue lives in `trade.rs`'s `allocation_gate` unit tests.

use super::common::{PAPER_FEE_ARGS, config_dir_in, kraken_in, log_fields};
use base64::Engine as _;
use predicates::prelude::*;

/// An isolated CLI pointed at a venue that answers nothing: fake creds, an
/// unreachable https URL, and the host allowlist relaxed for loopback.
fn kraken_offline(home: &tempfile::TempDir) -> assert_cmd::Command {
    let mut cmd = kraken_in(home);
    cmd.env("KRAKEN_API_KEY", "test-api-key")
        .env(
            "KRAKEN_API_SECRET",
            base64::engine::general_purpose::STANDARD.encode(b"test_secret_key_bytes_32_chars!!"),
        )
        .env("KRAKEN_SPOT_URL", "https://127.0.0.1:1")
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1");
    cmd
}

/// A funded live workspace without `workspace create`'s backing check: the
/// binary creates and funds it as paper, then the manifest's mode flips in
/// place — the same end state a promotion reaches, without needing a venue.
fn plant_funded_live_workspace(home: &tempfile::TempDir, name: &str) {
    kraken_in(home)
        .args([
            "workspace",
            "create",
            name,
            "--capital",
            "1000",
            "--mode",
            "paper",
            "-o",
            "json",
        ])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    let manifest_path = config_dir_in(home)
        .join("workspaces")
        .join(name)
        .join("workspace.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["mode"] = serde_json::json!("live");
    std::fs::write(&manifest_path, manifest.to_string()).unwrap();
}

/// The refusal needs no venue — that is the point: when the real balance
/// cannot be read the workspace stops spending, the same direction `workspace
/// create` fails, rather than trading blind against an unverifiable claim.
#[test]
fn an_unverifiable_backing_refuses_spending_without_a_venue() {
    let home = tempfile::tempdir().unwrap();
    plant_funded_live_workspace(&home, "prod");
    kraken_unsigned(&home)
        .args([
            "--workspace",
            "prod",
            "order",
            "buy",
            "BTC/USD",
            "0.03",
            "--type",
            "limit",
            "--price",
            "50000",
            "-o",
            "json",
        ])
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"error\":\"validation\""))
        .stdout(predicate::str::contains("\"refusal\":\"unverified\""))
        .stdout(predicate::str::contains("\"workspace\":\"prod\""))
        .stdout(predicate::str::contains(
            "cannot verify the account behind its allocation",
        ))
        .stdout(predicate::str::contains("still allowed"));
}

/// Opening a session window while the venue cannot confirm a mirrored open
/// order must fail closed: the reconcile runs inside `session start`, before
/// any marker or socket, and an unconfirmed fold refuses the start — else the
/// next mid-session sync would fold the stale fill inside the new window.
#[test]
fn session_start_refuses_when_open_orders_cannot_be_confirmed() {
    let home = tempfile::tempdir().unwrap();
    plant_funded_live_workspace(&home, "prod");
    let journal = config_dir_in(&home)
        .join("workspaces")
        .join("prod")
        .join("journal.jsonl");
    let open_order = serde_json::json!({
        "v": 1, "ts": "2026-01-01T00:01:00Z", "origin": "cli", "event": "order_submitted",
        "order": {
            "id": "OTXID-000000-0001", "pair": "BTCUSD", "base": "BTC", "quote": "USD",
            "side": "buy", "volume": "0.01", "price": "10000", "order_type": "limit",
            "reserved_asset": "USD", "reserved_amount": "100", "created_at": "2026-01-01T00:01:00Z"
        }
    });
    let mut contents = std::fs::read_to_string(&journal).unwrap();
    contents.push_str(&format!("{open_order}\n"));
    std::fs::write(&journal, contents).unwrap();

    kraken_unsigned(&home)
        .args([
            "--workspace",
            "prod",
            "session",
            "start",
            "--symbols",
            "BTC/USD",
            "--channels",
            "ticker",
            "-o",
            "json",
        ])
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"error\":\"validation\""))
        .stdout(predicate::str::contains(
            "could not confirm this workspace's open orders",
        ));
    assert!(
        !config_dir_in(&home)
            .join("workspaces")
            .join("prod")
            .join("sessions")
            .exists(),
        "the refusal must precede any session allocation"
    );
}

/// The exit order passes the gate — its failure is the unreachable venue,
/// proving the refusal above came from the gate and not the network.
#[test]
fn the_recovering_sell_passes_the_gate_and_fails_only_at_the_venue() {
    let home = tempfile::tempdir().unwrap();
    plant_funded_live_workspace(&home, "prod");
    // The ledger must hold the BTC it sells.
    let journal = config_dir_in(&home)
        .join("workspaces")
        .join("prod")
        .join("journal.jsonl");
    let fill = serde_json::json!({
        "v": 1, "ts": "2026-01-01T00:01:00Z", "origin": "cli", "event": "order_filled",
        "trade": {
            "id": "OTXID-000000-0001:fill", "order_id": "OTXID-000000-0001", "pair": "XBTUSD",
            "base": "BTC", "quote": "USD", "side": "buy", "volume": "0.001", "price": "50000",
            "fee": "0", "cost": "50", "filled_at": "2026-01-01T00:01:00Z"
        }
    });
    let mut contents = std::fs::read_to_string(&journal).unwrap();
    contents.push_str(&format!("{fill}\n"));
    std::fs::write(&journal, contents).unwrap();
    kraken_offline(&home)
        .args([
            "--workspace",
            "prod",
            "order",
            "sell",
            "BTC/USD",
            "0.001",
            "--type",
            "limit",
            "--price",
            "50000",
            "-o",
            "json",
        ])
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"error\":\"network\""))
        .stdout(predicate::str::contains("Insufficient").not());
}

fn real_money_notices(stderr: &[u8]) -> Vec<serde_json::Value> {
    log_fields(stderr, "kraken::real_money")
}

/// How often a command's stderr announced a live account, Kraken's or custom.
fn live_banners(stderr: &[u8]) -> usize {
    real_money_notices(stderr)
        .iter()
        .filter(|notice| {
            notice["message"]
                .as_str()
                .is_some_and(|message| message.starts_with("live: this goes to the "))
        })
        .count()
}

/// [`kraken_offline`] with Spot and Futures keys that cannot sign: a command
/// ends at its first signed request, so no retry waits on the dead venue.
fn kraken_unsigned(home: &tempfile::TempDir) -> assert_cmd::Command {
    const UNSIGNABLE: &str = "not base64!";
    let mut cmd = kraken_offline(home);
    cmd.env("KRAKEN_API_SECRET", UNSIGNABLE)
        .env("KRAKEN_FUTURES_URL", "https://127.0.0.1:1")
        .env("KRAKEN_FUTURES_API_KEY", "test-api-key")
        .env("KRAKEN_FUTURES_API_SECRET", UNSIGNABLE)
        .env_remove("KRAKEN_LOG_FORMAT")
        .env_remove("RUST_LOG");
    cmd
}

/// [`kraken_unsigned`] on Kraken's own hosts. The keys cannot sign, so a
/// command ends before its first request; a stray one meets a dead proxy.
fn kraken_unsigned_on_kraken_hosts(home: &tempfile::TempDir) -> assert_cmd::Command {
    let mut cmd = kraken_unsigned(home);
    cmd.env_remove("KRAKEN_SPOT_URL")
        .env_remove("KRAKEN_FUTURES_URL")
        .env_remove("KRAKEN_DANGER_ALLOW_ANY_URL_HOST")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("https_proxy", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    cmd
}

/// Spot and Futures verbs, each on its own venue's account.
const SPOT_AND_FUTURES_WRITES: [&[&str]; 2] = [
    &["order", "cancel", "OABC12-DEFG3-HIJKL4"],
    &["futures", "cancel-after", "120"],
];

#[test]
fn kraken_s_own_host_is_announced_as_real_money() {
    let home = tempfile::tempdir().unwrap();
    for argv in SPOT_AND_FUTURES_WRITES {
        let out = kraken_unsigned_on_kraken_hosts(&home)
            .args(argv)
            .args(["-o", "json", "--yes"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["error"], "auth", "{argv:?} sent a request: {result}");
        let notices = real_money_notices(&out.stderr);
        assert_eq!(notices.len(), 1, "{argv:?}: {stderr}");
        assert_eq!(
            notices[0]["message"],
            "live: this goes to the real Kraken account"
        );
        assert!(notices[0].get("real_money").is_none(), "{stderr}");
        assert!(notices[0].get("custom_host").is_none(), "{stderr}");
    }
}

/// A Spot override on another of Kraken's API hosts is still the real account.
#[test]
fn a_spot_override_on_another_kraken_api_host_is_the_real_kraken_account() {
    let home = tempfile::tempdir().unwrap();
    let out = kraken_unsigned_on_kraken_hosts(&home)
        .env("KRAKEN_SPOT_URL", "https://futures.kraken.com")
        .args([
            "order",
            "cancel",
            "OABC12-DEFG3-HIJKL4",
            "-o",
            "json",
            "--yes",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["error"], "auth", "sent a request: {result}");
    let notices = real_money_notices(&out.stderr);
    assert_eq!(notices.len(), 1, "{stderr}");
    assert_eq!(
        notices[0]["message"],
        "live: this goes to the real Kraken account"
    );
    assert!(notices[0].get("custom_host").is_none(), "{stderr}");
}

/// A live workspace allocates the Spot account, so on Kraken's host its notice
/// is real money too.
#[test]
fn a_live_workspace_on_kraken_s_host_is_announced_as_real_money() {
    let home = tempfile::tempdir().unwrap();
    plant_funded_live_workspace(&home, "prod");
    let out = kraken_unsigned_on_kraken_hosts(&home)
        .args([
            "--workspace",
            "prod",
            "order",
            "cancel",
            "OABC12-DEFG3-HIJKL4",
        ])
        .args(["-o", "json", "--yes"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let notices = real_money_notices(&out.stderr);
    assert_eq!(notices.len(), 1, "{stderr}");
    assert_eq!(notices[0]["workspace"], "prod");
    assert!(notices[0].get("real_money").is_none(), "{stderr}");
    assert!(notices[0].get("custom_host").is_none(), "{stderr}");
}

/// Regression: an override pointed at a test or fake venue was still announced
/// as the real Kraken account. A proxy may still forward to it, so the notice
/// never calls the money simulated.
#[test]
fn a_custom_host_is_announced_by_name_as_possibly_real_money() {
    let home = tempfile::tempdir().unwrap();
    for argv in SPOT_AND_FUTURES_WRITES {
        let out = kraken_unsigned(&home)
            .args(argv)
            .args(["-o", "json", "--yes"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !stderr.contains("real Kraken account"),
            "{argv:?}: {stderr}"
        );
        let notices = real_money_notices(&out.stderr);
        assert_eq!(notices.len(), 1, "{argv:?}: {stderr}");
        assert_eq!(
            notices[0]["message"],
            "live: this goes to the account at 127.0.0.1 (custom endpoint; may be real money)"
        );
        assert!(notices[0].get("real_money").is_none(), "{stderr}");
        assert_eq!(notices[0]["custom_host"], "127.0.0.1");
    }
}

/// Regression: only `order buy/sell/cancel/cancel-all` announced real money,
/// while the other real-account trading verbs went out unannounced. Each one
/// announces it exactly once, before its request is signed.
#[test]
fn every_real_account_trading_verb_announces_real_money_once() {
    let home = tempfile::tempdir().unwrap();
    for argv in [
        &[
            "order", "buy", "BTC/USD", "0.001", "--type", "limit", "--price", "50000",
        ][..],
        &["order", "cancel", "OABC12-DEFG3-HIJKL4"],
        &["order", "cancel-after", "60"],
        &[
            "order",
            "amend",
            "--txid",
            "OABC12-DEFG3-HIJKL4",
            "--limit-price",
            "51000",
        ],
        &["futures", "cancel-after", "120"],
    ] {
        let out = kraken_unsigned(&home)
            .args(argv)
            .args(["-o", "json"])
            .output()
            .unwrap();
        assert_eq!(
            live_banners(&out.stderr),
            1,
            "{argv:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Regression: moving the notice onto `tracing` let a `RUST_LOG` that names
/// another crate, or silences warnings, drop it.
#[test]
fn a_narrow_rust_log_keeps_the_real_money_notice() {
    let home = tempfile::tempdir().unwrap();
    for rust_log in ["off", "error", "kraken_rest=debug"] {
        let out = kraken_unsigned(&home)
            .env("RUST_LOG", rust_log)
            .args([
                "order",
                "cancel",
                "OABC12-DEFG3-HIJKL4",
                "-o",
                "json",
                "--yes",
            ])
            .output()
            .unwrap();
        assert_eq!(
            live_banners(&out.stderr),
            1,
            "RUST_LOG={rust_log}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn live_cancel_errors_and_warnings_are_json_with_default_logging() {
    let home = tempfile::tempdir().unwrap();
    let args = ["order", "cancel", "OABC12-DEFG3-HIJKL4"];
    let out = kraken_unsigned(&home)
        .args(args)
        .args(["-o", "json", "--yes"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(result["error"].is_string());
    let events: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        events
            .iter()
            .any(|event| event["level"] == "WARN" && event["target"] == "kraken::real_money")
    );
}

/// A live workspace's trading verbs say once that the money is real and what
/// the workspace is.
#[test]
fn a_live_workspace_order_announces_real_money_once() {
    let home = tempfile::tempdir().unwrap();
    plant_funded_live_workspace(&home, "prod");
    let out = kraken_unsigned(&home)
        .args([
            "--workspace",
            "prod",
            "order",
            "buy",
            "BTC/USD",
            "0.001",
            "--type",
            "limit",
            "--price",
            "50000",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(live_banners(&out.stderr), 1, "{stderr}");
    assert!(stderr.lines().any(|line| {
        serde_json::from_str::<serde_json::Value>(line).is_ok_and(|notice| {
            notice["fields"]["workspace"] == "prod"
                && notice["fields"]["custom_host"] == "127.0.0.1"
        })
    }));
    assert_eq!(
        stderr
            .matches("workspace 'prod' is an allocation ledger over that account")
            .count(),
        1,
        "{stderr}"
    );
}

/// Nothing real moves on paper or in a dry run, so nothing is announced.
#[test]
fn paper_and_validate_only_orders_announce_nothing() {
    let home = tempfile::tempdir().unwrap();
    kraken_in(&home)
        .args([
            "workspace",
            "create",
            "sim",
            "--capital",
            "1000",
            "--mode",
            "paper",
            "-o",
            "json",
        ])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
    let limit = [
        "order", "buy", "BTC/USD", "0.001", "--type", "limit", "--price", "50000",
    ];
    for argv in [
        [&["--workspace", "sim"][..], &limit[..]].concat(),
        [&limit[..], &["--validate"][..]].concat(),
    ] {
        let out = kraken_unsigned(&home)
            .args(&argv)
            .args(["-o", "json"])
            .output()
            .unwrap();
        assert_eq!(
            live_banners(&out.stderr),
            0,
            "{argv:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
