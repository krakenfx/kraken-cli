//! Background GitHub release checks shared by the three executable entry
//! points.

use crate::{config, logging::RELEASE_TARGET, release};
use chrono::Utc;
use kraken_release::{
    installed_version,
    update::{DETAILS_COMMAND, ReleaseCheck, UpdateNotice},
};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const WORKER: &str = "--internal-refresh-release-cache";
const LATEST_URL: &str = "https://api.github.com/repos/krakenfx/kraken-cli/releases/latest";

fn cache_path() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("kraken/update-check.json"))
}

fn cached(path: &Path) -> Option<ReleaseCheck> {
    let file = fs::File::open(path).ok()?;
    serde_json::from_reader(file.take(4096)).ok()
}

/// The cached notice as one log event, so `-o json` keeps stderr to JSON lines.
pub fn announce(disabled: bool) {
    if let Some(notice) = notice(disabled) {
        tracing::info!(
            target: RELEASE_TARGET,
            latest = %notice.latest(),
            installed = %notice.installed(),
            details = DETAILS_COMMAND,
            "{notice}"
        );
    }
}

/// Read only local state on the user's command path. A cold cache can notify on
/// a later invocation.
pub fn notice(disabled: bool) -> Option<UpdateNotice> {
    let enabled = !disabled && config::update_check_enabled();
    notice_from_cache(enabled, &cache_path()?, spawn_worker)
}

fn notice_from_cache(enabled: bool, path: &Path, spawn: impl FnOnce()) -> Option<UpdateNotice> {
    if !enabled {
        return None;
    }
    if let Some(check) = cached(path)
        && check.fresh_at(Utc::now())
    {
        return check.notice(installed_version());
    }
    spawn();
    None
}

fn spawn_worker() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut worker = Command::new(exe);
    worker
        .arg(WORKER)
        .env_clear()
        .envs(config::release_worker_environment())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut worker, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut worker, 0x0800_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
    if let Ok(mut child) = worker.spawn() {
        // Long-lived shell and MCP parents reap the worker without waiting for it on
        // shutdown.
        let _ = std::thread::Builder::new().spawn(move || child.wait());
    }
}

/// Intercept the private worker invocation before clap, credentials or normal
/// startup.
pub fn run_worker_if_requested() -> bool {
    if !std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from(WORKER)])
    {
        return false;
    }
    // The parent checks opt-out before spawning. A direct invocation bypasses clap.
    if !config::worker_opted_out()
        && config::update_check_enabled()
        && let Some(path) = cache_path()
        && let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    {
        runtime.block_on(refresh(&path, LATEST_URL));
    }
    true
}

async fn refresh(path: &Path, url: &str) -> Option<()> {
    fs::create_dir_all(path.parent()?).ok()?;
    // Keep the sidecar inode in place: simultaneous starts must all contend for the
    // same lock.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
        .ok()?;
    lock.try_lock().ok()?;
    let now = Utc::now();
    if cached(path).is_some_and(|check| check.fresh_at(now)) {
        return None;
    }
    let attempt = ReleaseCheck::attempted(now);
    kraken_recording::write_json_atomic(path, &attempt).ok()?;
    let result = attempt.with_github_release(&release::fetch_latest(url).await?)?;
    kraken_recording::write_json_atomic(path, &result).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{header, method, path},
    };

    #[test]
    fn a_missing_cache_starts_a_worker_only_when_checks_are_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("check.json");
        for (enabled, expected_spawns) in [(false, 0), (true, 1)] {
            let mut spawns = 0;
            assert!(notice_from_cache(enabled, &cache, || spawns += 1).is_none());
            assert_eq!(spawns, expected_spawns);
        }
    }

    #[tokio::test]
    async fn only_the_first_refresh_fetches_a_release_within_the_week() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/latest"))
            .and(header("user-agent", "kraken-cli"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v99.0.0", "draft": false, "prerelease":false
            })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("check.json");
        let url = format!("{}/latest", server.uri());
        tokio::join!(refresh(&cache, &url), refresh(&cache, &url));
        refresh(&cache, &url).await;
        assert!(
            cached(&cache)
                .unwrap()
                .notice(installed_version())
                .is_some()
        );
        assert!(cache.with_extension("lock").is_file());
    }

    #[tokio::test]
    async fn a_held_lock_leaves_the_stale_cache_untouched() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("check.json");
        let stale = r#"{"checked_at":"2000-01-01T00:00:00Z","latest_version":"99.0.0"}"#;
        fs::write(&cache, stale).unwrap();
        let lock = fs::File::create(cache.with_extension("lock")).unwrap();
        lock.try_lock().unwrap();

        refresh(&cache, &server.uri()).await;

        assert_eq!(fs::read_to_string(&cache).unwrap(), stale);
    }

    #[tokio::test]
    async fn an_expired_positive_cache_goes_silent_and_a_failed_check_is_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("check.json");
        fs::write(
            &cache,
            br#"{"checked_at":"2000-01-01T00:00:00Z","latest_version":"99.0.0"}"#,
        )
        .unwrap();
        refresh(&cache, &server.uri()).await;
        refresh(&cache, &server.uri()).await;
        let check = cached(&cache).unwrap();
        assert!(check.fresh_at(Utc::now()));
        assert!(check.notice(installed_version()).is_none());
    }
}
