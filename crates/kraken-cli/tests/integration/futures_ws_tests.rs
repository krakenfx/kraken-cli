//! `kraken futures ws` against a loopback host that drops every connection: a
//! stop signal ends the feed while it waits to reconnect, and the command exits
//! 0.

use super::common::{counting_host, kraken_process_in};
use std::{
    io::{BufRead, BufReader},
    process::{Child, ChildStderr, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// The feed logs this just before it waits to reconnect.
const RETRYING: &str = "connection failed, retrying";
/// The first wait, so a backoff deaf to the stop outlasts `EXIT_DEADLINE`.
const RECONNECT_BASE_MS: &str = "60000";
/// Start-up and the first dial, which a full parallel run can slow to many
/// seconds.
const RETRY_DEADLINE: Duration = Duration::from_secs(60);
/// Still short of the first wait, so a backoff deaf to the stop fails.
const EXIT_DEADLINE: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

#[test]
fn ctrl_c_while_reconnecting_exits_cleanly() {
    assert_stops_cleanly("INT");
}

#[test]
fn sigterm_while_reconnecting_exits_cleanly() {
    assert_stops_cleanly("TERM");
}

#[test]
fn sighup_while_reconnecting_exits_cleanly() {
    assert_stops_cleanly("HUP");
}

fn assert_stops_cleanly(signal: &str) {
    let home = tempfile::tempdir().unwrap();
    let (host, _dials) = counting_host();
    let mut feed = kraken_process_in(&home)
        .env("KRAKEN_FUTURES_WS_URL", format!("wss://{host}"))
        .env("KRAKEN_DANGER_ALLOW_ANY_URL_HOST", "1")
        // The test waits on a default-level warning, so no runner filter may hide it.
        .env_remove("RUST_LOG")
        .env_remove("KRAKEN_LOG_FORMAT")
        .args(["futures", "ws", "ticker", "PF_XBTUSD", "-o", "json"])
        .args(["--ws-reconnect-base-ms", RECONNECT_BASE_MS])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = Stderr::follow(feed.stderr.take().unwrap());

    let retrying = poll_until(&mut feed, RETRY_DEADLINE, |feed| {
        if stderr.contains(RETRYING) {
            Some(Ok(()))
        } else {
            feed.try_wait().unwrap().map(Err)
        }
    });
    if retrying != Some(Ok(())) {
        let output = feed.wait_with_output().unwrap();
        panic!(
            "the feed never retried ({retrying:?}): {}{}",
            String::from_utf8_lossy(&output.stdout),
            stderr.finish()
        );
    }
    let sent = std::process::Command::new("kill")
        .args([format!("-{signal}"), feed.id().to_string()])
        .status()
        .unwrap();
    if !sent.success() {
        feed.kill().unwrap();
        panic!("kill -{signal} failed");
    }

    let status = poll_until(&mut feed, EXIT_DEADLINE, |feed| feed.try_wait().unwrap());
    let output = feed.wait_with_output().unwrap();
    let stderr = stderr.finish();
    let status = status.unwrap_or_else(|| panic!("SIG{signal} left the feed running: {stderr}"));
    assert!(
        status.success(),
        "SIG{signal} ended the feed with {status}: {stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "a stopped feed prints no error envelope: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// Polls `probe` until it yields; a feed still running at `deadline` is killed
/// and yields `None`.
fn poll_until<T>(
    feed: &mut Child,
    deadline: Duration,
    mut probe: impl FnMut(&mut Child) -> Option<T>,
) -> Option<T> {
    let start = Instant::now();
    loop {
        if let Some(found) = probe(feed) {
            return Some(found);
        }
        if start.elapsed() > deadline {
            feed.kill().unwrap();
            return None;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// The feed's stderr, read on its own thread so a test can wait for a line.
struct Stderr {
    text: Arc<Mutex<String>>,
    reader: JoinHandle<()>,
}

impl Stderr {
    fn follow(pipe: ChildStderr) -> Self {
        let text = Arc::<Mutex<String>>::default();
        let sink = Arc::clone(&text);
        let reader = thread::spawn(move || {
            for line in BufReader::new(pipe).lines() {
                let mut text = sink.lock().unwrap();
                text.push_str(&line.unwrap());
                text.push('\n');
            }
        });
        Self { text, reader }
    }

    fn contains(&self, needle: &str) -> bool {
        self.text.lock().unwrap().contains(needle)
    }

    /// All of it, once the feed has exited and closed the pipe.
    fn finish(self) -> String {
        self.reader.join().unwrap();
        self.text.lock().unwrap().clone()
    }
}
