//! The CLI config directory, typed CLI preferences and setting names used in
//! messages. [`kraken_auth::CredentialStore`] owns both config tables.
use crate::errors::{KrakenError, Result};
use clap::builder::{FalseyValueParser, TypedValueParser};
pub use kraken_auth::StoredKeys;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;
use std::path::PathBuf;

#[skip_serializing_none]
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct SettingsConfig {
    pub(crate) default_pair: Option<String>,
    pub(crate) output: Option<String>,
    pub(crate) update_check: Option<bool>,
}

/// `kraken` under the platform config directory (`dirs::config_dir`).
pub fn config_dir() -> Result<PathBuf> {
    config_root().ok_or_else(no_config_dir)
}

/// [`config_dir`], or `None` where the platform names no config directory.
pub(crate) fn config_root() -> Option<PathBuf> {
    dirs::config_dir().map(|base| base.join("kraken"))
}

pub(crate) fn no_config_dir() -> KrakenError {
    KrakenError::Config("Cannot determine config directory".into())
}

pub(crate) fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

/// The stored API keys, in the same file as the settings.
pub(crate) fn credential_store() -> Result<kraken_auth::CredentialStore> {
    Ok(kraken_auth::CredentialStore::new(config_path()?))
}

/// The keys stored in `config.toml`, read on first use. A front-end passes them
/// in, so resolution reads no file a test did not choose.
pub fn stored_keys() -> StoredKeys {
    match credential_store() {
        Ok(store) => StoredKeys::new(store),
        // No config dir, no stored key: the commands that need none still run.
        Err(error) => {
            tracing::warn!(%error, "could not read the stored API keys");
            StoredKeys::default()
        }
    }
}

/// Writes the `[settings]` table through the one writer of `config.toml`, so
/// the `[auth]` table and its 0600 mode stay intact.
pub(crate) fn save_settings(settings: &SettingsConfig) -> Result<()> {
    Ok(credential_store()?.patch_settings(settings)?)
}

pub(crate) fn update_check_enabled() -> bool {
    credential_store()
        .and_then(|store| Ok(store.settings::<SettingsConfig>()?))
        .is_ok_and(|settings| settings.update_check.unwrap_or(true))
}

/// A public release worker needs its local paths and certificate setup, never
/// venue credentials.
pub(crate) fn release_worker_environment()
-> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    [
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "SystemRoot",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ]
    .into_iter()
    .filter_map(|key| std::env::var_os(key).map(|value| (key, value)))
}

pub(crate) fn worker_opted_out() -> bool {
    env_flag("KRAKEN_NO_UPDATE_CHECK")
}

/// Whether a CI service runs this command: `CI` set to a true-like value.
#[must_use]
pub fn in_ci() -> bool {
    env_flag("CI")
}

/// A flag variable read as clap reads `#[arg(env)]` flags: unset, or a value
/// clap's `FalseyValueParser` reads as false, is off.
fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| {
        FalseyValueParser::new()
            .parse_ref(&clap::Command::new("kraken"), None, &value)
            .unwrap_or(true)
    })
}

/// A URL override's flag (without `--`) and env var. clap reads the value under
/// these names and a refusal is labelled with them, so a rename changes both.
#[derive(Clone, Copy)]
pub(crate) struct UrlOverride {
    pub(crate) flag: &'static str,
    pub(crate) env: &'static str,
}

impl UrlOverride {
    pub(crate) fn label(self) -> String {
        format!("--{} / {}", self.flag, self.env)
    }
}

pub(crate) const SPOT_URL: UrlOverride = UrlOverride {
    flag: "api-url",
    env: "KRAKEN_SPOT_URL",
};
pub(crate) const FUTURES_URL: UrlOverride = UrlOverride {
    flag: "futures-url",
    env: "KRAKEN_FUTURES_URL",
};
pub(crate) const WS_PUBLIC_URL: UrlOverride = UrlOverride {
    flag: "ws-public-url",
    env: "KRAKEN_WS_PUBLIC_URL",
};
pub(crate) const WS_AUTH_URL: UrlOverride = UrlOverride {
    flag: "ws-auth-url",
    env: "KRAKEN_WS_AUTH_URL",
};
pub(crate) const WS_L3_URL: UrlOverride = UrlOverride {
    flag: "ws-l3-url",
    env: "KRAKEN_WS_L3_URL",
};
pub(crate) const WS_FUTURES_URL: UrlOverride = UrlOverride {
    flag: "ws-futures-url",
    env: "KRAKEN_FUTURES_WS_URL",
};
pub(crate) const OAUTH_AUTHORIZE_URL: UrlOverride = UrlOverride {
    flag: "oauth-authorize-url",
    env: "KRAKEN_OAUTH_AUTHORIZE_URL",
};
pub(crate) const FEEDBACK_ENDPOINT: UrlOverride = UrlOverride {
    flag: "feedback-endpoint",
    env: "KRAKEN_FEEDBACK_ENDPOINT",
};

pub(crate) const OAUTH_CLIENT_ID_ENV: &str = "KRAKEN_OAUTH_CLIENT_ID";
pub(crate) const DANGER_ACCEPT_INVALID_CERTS_ENV: &str = "KRAKEN_DANGER_ACCEPT_INVALID_CERTS";
pub(crate) const DANGER_ALLOW_ANY_URL_HOST_ENV: &str = "KRAKEN_DANGER_ALLOW_ANY_URL_HOST";

/// Whether the [`NO_COLOR`](https://no-color.org/) convention is active: the
/// variable is present and non-empty. Read here so the logging layer
/// ([`crate::logging`]) never touches the environment directly.
pub(crate) fn no_color() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    /// clap reads configuration env vars (`#[arg(env)]` in [`crate::cli`]).
    /// Exempt: `telemetry.rs` (agent markers, `KRAKEN_AGENT_CLIENT`,
    /// `KRAKEN_INSTANCE_ID`) and `config.rs` (`NO_COLOR`).
    #[test]
    fn env_reads_are_centralised() {
        use std::{fs, path::Path};

        const ALLOWED: &[&str] = &["config.rs", "telemetry.rs"];

        fn check_dir(dir: &Path, allowed: &[&str]) {
            for entry in fs::read_dir(dir).expect("read src dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    check_dir(&path, allowed);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if allowed.contains(&name) {
                        continue;
                    }
                    let src = fs::read_to_string(&path).expect("read source file");
                    assert!(
                        !src.contains("env::var"),
                        "{} reads an environment variable directly; route it through the \
                         accessors in config.rs (or clap's #[arg(env = ...)]) instead",
                        path.display()
                    );
                }
            }
        }

        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        check_dir(&src_dir, ALLOWED);
    }
}
