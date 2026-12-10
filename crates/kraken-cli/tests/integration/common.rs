//! Shared helpers for driving the real binary against an isolated config
//! home, so no test can touch the developer's own state.

use assert_cmd::Command;
use std::{
    net::{SocketAddr, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub(super) const PAPER_FEE_ARGS: [&str; 4] =
    ["--maker-fee-rate", "0.0012", "--taker-fee-rate", "0.0025"];

fn binary(path: &str) -> std::process::Command {
    let mut command = std::process::Command::new(path);
    command.env("KRAKEN_NO_UPDATE_CHECK", "true");
    command
}

pub(crate) fn kraken() -> Command {
    Command::from_std(binary(env!("CARGO_BIN_EXE_kraken")))
}

/// The MCP server binary with isolated config home.
pub(super) fn kraken_mcp_in(home: &tempfile::TempDir) -> Command {
    Command::from_std(kraken_mcp_process(home))
}

#[cfg(unix)]
pub(super) fn kraken_shell_in(home: &tempfile::TempDir) -> Command {
    Command::from_std(scoped(binary(env!("CARGO_BIN_EXE_kraken-shell")), home))
}

/// The same server as a live process, for a test that acts between calls.
pub(super) fn kraken_mcp_process(home: &tempfile::TempDir) -> std::process::Command {
    scoped(binary(env!("CARGO_BIN_EXE_kraken-mcp")), home)
}

pub(crate) fn kraken_in(home: &tempfile::TempDir) -> Command {
    Command::from_std(kraken_process_in(home))
}

pub(super) fn kraken_process_in(home: &tempfile::TempDir) -> std::process::Command {
    scoped(binary(env!("CARGO_BIN_EXE_kraken")), home)
}

pub(super) fn fund_paper(home: &tempfile::TempDir, name: &str, capital: &str) {
    kraken_in(home)
        .args(["paper", "init", name, "--capital", capital])
        .args(PAPER_FEE_ARGS)
        .assert()
        .success();
}

/// Point a binary at an isolated config home.
fn scoped(mut cmd: std::process::Command, home: &tempfile::TempDir) -> std::process::Command {
    cmd.env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env_remove("KRAKEN_SESSION")
        .env_remove("KRAKEN_WORKSPACE");
    cmd
}

/// The config dir the binary resolves under [`kraken_in`]'s env:
/// `dirs::config_dir()` follows HOME on macOS and XDG_CONFIG_HOME elsewhere.
pub(crate) fn config_dir_in(home: &tempfile::TempDir) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        home.path()
            .join("Library")
            .join("Application Support")
            .join("kraken")
    } else {
        home.path().join(".config").join("kraken")
    }
}

/// The `fields` of each JSON-logged stderr event on `target`.
pub(super) fn log_fields(stderr: &[u8], target: &str) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["target"] == target)
        .map(|event| event["fields"].clone())
        .collect()
}

/// A loopback host that accepts each connection and drops it at once, counting
/// them once dropped: no handshake with it ever completes.
pub(super) fn counting_host() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
            counter.fetch_add(1, Ordering::SeqCst);
        }
    });
    (host, hits)
}
