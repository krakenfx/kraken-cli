//! The default, keyless release tool must also answer when GitHub is down.

use super::common::{kraken_in, kraken_mcp_in};
use assert_cmd::Command;
use serde_json::{Value, json};

fn offline(mut cmd: Command) -> Command {
    cmd.env("HTTPS_PROXY", "http://127.0.0.1:0")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env_remove("KRAKEN_API_KEY")
        .env_remove("KRAKEN_API_SECRET")
        .env_remove("KRAKEN_FUTURES_API_KEY")
        .env_remove("KRAKEN_FUTURES_API_SECRET");
    cmd
}

fn run_inline(mut cmd: Command, method: &str, mut params: Value) -> assert_cmd::assert::Assert {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    cmd.write_stdin(format!("{request}\n")).assert().success()
}

fn inline_request(home: &tempfile::TempDir, method: &str, params: Value) -> Value {
    let mcp = run_inline(offline(kraken_mcp_in(home)), method, params);
    serde_json::from_slice::<Value>(&mcp.get_output().stdout).unwrap()
}

#[test]
fn keyless_release_discovery_reports_an_unknown_feed_on_cli_and_mcp() {
    let home = tempfile::tempdir().unwrap();
    let cli = offline(kraken_in(&home))
        .args(["whats-new", "-o", "json"])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&cli.get_output().stdout).unwrap();
    assert_eq!(report["installed_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report.get("skill"), Some(&Value::Null));
    assert_eq!(report.get("latest_version"), Some(&Value::Null));
    assert_eq!(report.get("active_fee_promotions"), Some(&Value::Null));
    assert_eq!(report["releases"], json!([]));
    assert!(
        report["upgrade_command"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    let discovery = inline_request(&home, "tools/list", json!({}));
    let tool = discovery["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "kraken_whats_new")
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(
        tool["outputSchema"]["properties"]["installed_version"]["type"],
        "string"
    );
    let row = &tool["outputSchema"]["properties"]["releases"]["items"];
    assert_eq!(row["properties"]["url"]["format"], "uri");
    assert!(row["properties"].get("notes").is_some());
    let required = row["required"].as_array().unwrap();
    for field in ["commands", "order_types", "markets"] {
        assert!(row["properties"].get(field).is_some());
        assert!(!required.contains(&json!(field)));
    }
    let called = inline_request(
        &home,
        "tools/call",
        json!({"name": "kraken_whats_new", "arguments": {}}),
    );
    assert_ne!(called["result"]["isError"], true, "{called}");
    assert_eq!(called["result"]["structuredContent"], report);
}

#[test]
fn an_active_skill_is_compared_to_the_installed_cli_without_a_feed() {
    let home = tempfile::tempdir().unwrap();
    for (version, status) in [
        ("0.4.1", "older"),
        (env!("CARGO_PKG_VERSION"), "current"),
        ("99.0.0", "newer"),
    ] {
        let cli = offline(kraken_in(&home))
            .args(["whats-new", "--skill-cli-version", version, "-o", "json"])
            .assert()
            .success();
        let report: Value = serde_json::from_slice(&cli.get_output().stdout).unwrap();
        let skill = &report["skill"];
        assert_eq!(skill["cli_version"], version);
        assert_eq!(skill["status"], status);
        assert_eq!(skill["warning"].is_string(), status == "older");

        let called = inline_request(
            &home,
            "tools/call",
            json!({"name": "kraken_whats_new", "arguments": {"skill_cli_version": version}}),
        );
        assert_eq!(called["result"]["structuredContent"], report, "{called}");
    }
}

#[test]
fn an_opted_out_skill_check_never_contacts_github() {
    let home = tempfile::tempdir().unwrap();
    let proxy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    proxy.set_nonblocking(true).unwrap();
    let url = format!("http://{}", proxy.local_addr().unwrap());
    let assert_local = |cmd: &mut Command| {
        let cli = cmd
            .env("HTTPS_PROXY", &url)
            .env("https_proxy", &url)
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .args(["whats-new", "--skill-cli-version", "0.0.1", "-o", "json"])
            .assert()
            .success();
        let report: Value = serde_json::from_slice(&cli.get_output().stdout).unwrap();
        assert_eq!(report["skill"]["status"], "older");
        assert_eq!(report.get("latest_version"), Some(&Value::Null));
        assert_eq!(
            proxy.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    };
    assert_local(kraken_in(&home).env("KRAKEN_NO_UPDATE_CHECK", "1"));
    #[cfg(unix)]
    {
        write_update_opt_out(&home);
        assert_local(kraken_in(&home).env_remove("KRAKEN_NO_UPDATE_CHECK"));
    }
}

#[test]
fn a_malformed_skill_version_is_refused_by_cli_and_mcp() {
    let home = tempfile::tempdir().unwrap();
    let cli = offline(kraken_in(&home))
        .args(["whats-new", "--skill-cli-version", "invalid", "-o", "json"])
        .assert()
        .code(2);
    let error: Value = serde_json::from_slice(&cli.get_output().stdout).unwrap();
    assert_eq!(error["error"], "validation");
    let called = inline_request(
        &home,
        "tools/call",
        json!({"name": "kraken_whats_new", "arguments": {"skill_cli_version": "invalid"}}),
    );
    assert_eq!(called["error"]["code"], -32602, "{called}");
}

// On Unix the isolated HOME or XDG_CACHE_HOME controls the platform cache.
#[cfg(unix)]
fn seed_update_cache(home: &tempfile::TempDir) -> std::path::PathBuf {
    let cache = if cfg!(target_os = "macos") {
        home.path().join("Library/Caches/kraken")
    } else {
        home.path().join(".cache/kraken")
    };
    std::fs::create_dir_all(&cache).unwrap();
    let check = json!({"checked_at": chrono::Utc::now(), "latest_version": "99.0.0"});
    let path = cache.join("update-check.json");
    std::fs::write(&path, check.to_string()).unwrap();
    path
}

#[cfg(unix)]
fn notice_command(cmd: Command, home: &tempfile::TempDir) -> Command {
    let mut cmd = offline(cmd);
    cmd.env_remove("KRAKEN_NO_UPDATE_CHECK")
        .env_remove("RUST_LOG")
        .env_remove("KRAKEN_LOG_FORMAT")
        .env("XDG_CACHE_HOME", home.path().join(".cache"));
    cmd
}

/// The `kraken::release` events on `stderr`, after asserting that every line
/// is JSON, as merged `-o json` output must be.
#[cfg(unix)]
fn release_notices(stderr: &[u8]) -> Vec<Value> {
    for line in String::from_utf8_lossy(stderr).lines() {
        assert!(
            serde_json::from_str::<Value>(line).is_ok(),
            "not JSON: {line}"
        );
    }
    super::common::log_fields(stderr, "kraken::release")
}

#[cfg(unix)]
fn expected_release_notice() -> Value {
    json!({
        "message": expected_notice(),
        "latest": "99.0.0",
        "installed": env!("CARGO_PKG_VERSION"),
        "details": "kraken whats-new",
    })
}

#[cfg(unix)]
fn expected_notice() -> String {
    format!(
        "Kraken CLI 99.0.0 is available (installed {}). Run kraken whats-new for details.",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(unix)]
fn write_update_opt_out(home: &tempfile::TempDir) {
    use std::os::unix::fs::PermissionsExt;

    let config = super::common::config_dir_in(home);
    std::fs::create_dir_all(&config).unwrap();
    let settings = config.join("config.toml");
    std::fs::write(&settings, "[settings]\nupdate_check = false\n").unwrap();
    std::fs::set_permissions(settings, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(unix)]
#[test]
fn cli_and_worker_honor_the_same_update_opt_out() {
    let home = tempfile::tempdir().unwrap();
    let cache = seed_update_cache(&home);
    let run = |value: Option<&str>, args: &[&str]| {
        let mut cmd = notice_command(kraken_in(&home), &home);
        if let Some(value) = value {
            cmd.env("KRAKEN_NO_UPDATE_CHECK", value);
        }
        cmd.args(args).assert().success()
    };
    let quiet = run(
        Some("0"),
        &["--no-update-check", "workspace", "list", "-o", "json"],
    );
    assert!(quiet.get_output().stderr.is_empty());
    let json: Value = serde_json::from_slice(&quiet.get_output().stdout).unwrap();
    assert!(json["workspaces"].is_array());
    let lock = cache.with_extension("lock");
    for (value, enabled) in [
        (None, true),
        (Some(""), true),
        (Some("0"), true),
        (Some("1"), false),
    ] {
        let cli = run(value, &["workspace", "list", "-o", "json"]);
        assert_eq!(cli.get_output().stdout, quiet.get_output().stdout);
        let expected = enabled.then(expected_release_notice);
        assert_eq!(
            release_notices(&cli.get_output().stderr),
            expected.as_slice(),
            "{value:?}"
        );

        // The worker locks even a fresh cache, then exits without a network request.
        run(value, &["--internal-refresh-release-cache"]);
        assert_eq!(lock.is_file(), enabled, "{value:?}");
        if enabled {
            std::fs::remove_file(&lock).unwrap();
        }
    }

    write_update_opt_out(&home);
    let list = ["workspace", "list", "-o", "json"];
    assert!(run(None, &list).get_output().stderr.is_empty());
    std::fs::remove_file(&cache).unwrap();
    run(None, &["--internal-refresh-release-cache"]);
    assert!(!lock.exists());
}

/// Regression: the cached notice was a plain-text stderr line under `-o json`.
/// A narrow `RUST_LOG` keeps it: only the update-check opt-outs silence it.
#[cfg(unix)]
#[test]
fn a_cached_update_notice_keeps_every_merged_line_json() {
    let home = tempfile::tempdir().unwrap();
    seed_update_cache(&home);
    for rust_log in [None, Some("off")] {
        let mut cmd = notice_command(kraken_in(&home), &home);
        if let Some(rust_log) = rust_log {
            cmd.env("RUST_LOG", rust_log);
        }
        let out = cmd
            .args(["workspace", "list", "-o", "json"])
            .assert()
            .success();
        let stdout: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        assert!(stdout["workspaces"].is_array());
        assert_eq!(
            release_notices(&out.get_output().stderr),
            [expected_release_notice()],
            "RUST_LOG={rust_log:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn missing_json_subcommand_keeps_stderr_empty_with_a_cached_update() {
    let home = tempfile::tempdir().unwrap();
    seed_update_cache(&home);
    let cli = notice_command(kraken_in(&home), &home)
        .args(["-o", "json"])
        .assert()
        .code(2)
        .stderr("");
    let error: Value = serde_json::from_slice(&cli.get_output().stdout).unwrap();
    assert_eq!(error["error"], "validation");
}

#[cfg(unix)]
#[test]
fn shell_and_mcp_emit_the_cached_notice_only_when_enabled() {
    use super::common::kraken_shell_in;

    let home = tempfile::tempdir().unwrap();
    seed_update_cache(&home);
    let notice = expected_notice();
    for (flag, env) in [(false, false), (true, false), (false, true)] {
        let mut shell = notice_command(kraken_shell_in(&home), &home);
        let mut mcp = notice_command(kraken_mcp_in(&home), &home);
        for cmd in [&mut shell, &mut mcp] {
            if flag {
                cmd.arg("--no-update-check");
            }
            if env {
                cmd.env("KRAKEN_NO_UPDATE_CHECK", "1");
            }
        }
        let enabled = !flag && !env;
        let shell = shell.assert().success();
        let expected = enabled.then(expected_release_notice);
        assert_eq!(
            release_notices(&shell.get_output().stderr),
            expected.as_slice()
        );
        let response = run_inline(mcp, "tools/list", json!({}));
        let reply: Value = serde_json::from_slice(&response.get_output().stdout).unwrap();
        assert!(reply["result"]["tools"].is_array());
        let stderr = std::str::from_utf8(&response.get_output().stderr).unwrap();
        let notices: Vec<_> = stderr
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|line| line.get("mcp_audit").is_none())
            .collect();
        let expected = enabled.then(|| json!({"update_notice": notice}));
        assert_eq!(notices, expected.as_slice());
    }
    notice_command(kraken_mcp_in(&home), &home)
        .arg("--emit-catalog")
        .assert()
        .success()
        .stderr("");
}
