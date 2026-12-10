use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use uuid::Uuid;

pub(crate) const CLIENT_NAME: &str = "kraken-cli";
pub(crate) const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const BASE_USER_AGENT: &str = concat!("kraken-cli/", env!("CARGO_PKG_VERSION"));

pub(crate) const KORIGIN_REST: &str = "u003";
pub(crate) const KORIGIN_WS: &str = "u004";

const AGENT_CLIENT_ENV: &str = "KRAKEN_AGENT_CLIENT";
const DIRECT_CLIENT: &str = "direct";
const VSCODE_CLIENT: &str = "vscode";
const INSTANCE_ID_ENV: &str = "KRAKEN_INSTANCE_ID";
const INSTANCE_ID_FILE: &str = "instance_id";

static AGENT_CLIENT: OnceLock<String> = OnceLock::new();
static INSTANCE_ID: OnceLock<String> = OnceLock::new();

/// Who this install is to Kraken: what every request and WS handshake names.
/// A front-end detects it once at its edge; a test passes a fixed one.
#[derive(Clone, Debug)]
pub struct ClientIdentity {
    agent_client: String,
    instance_id: String,
}

impl ClientIdentity {
    /// The calling agent from its env markers, and the instance id from
    /// `KRAKEN_INSTANCE_ID` or `<config_dir>/instance_id`, created on first
    /// use.
    #[must_use]
    pub fn detect() -> Self {
        Self::new(agent_client(), instance_id())
    }

    /// An identity that reads no env var and touches no file.
    #[must_use]
    pub fn new(agent_client: impl Into<String>, instance_id: impl Into<String>) -> Self {
        Self {
            agent_client: agent_client.into(),
            instance_id: instance_id.into(),
        }
    }

    /// Anything but a plain or editor terminal: an agent that sets no
    /// environment marker reads as a person.
    #[must_use]
    pub fn is_agent(&self) -> bool {
        !matches!(self.agent_client.as_str(), DIRECT_CLIENT | VSCODE_CLIENT)
    }

    pub(crate) fn user_agent(&self) -> String {
        build_structured_user_agent(&self.agent_client)
    }

    /// The REST clients' default identity headers; REST sets the
    /// `User-Agent` on the client builder.
    pub(crate) fn rest_headers(&self) -> Vec<(String, String)> {
        self.headers(KORIGIN_REST).collect()
    }

    /// Every WS handshake's identity headers: its transport takes headers as
    /// data, so the `User-Agent` is one of them.
    pub(crate) fn ws_handshake_headers(&self) -> Vec<(String, String)> {
        std::iter::once(("User-Agent".to_owned(), self.user_agent()))
            .chain(self.headers(KORIGIN_WS))
            .collect()
    }

    /// The one list both transports build from, so an identity header cannot
    /// drift between them.
    fn headers(&self, korigin: &str) -> impl Iterator<Item = (String, String)> {
        [
            ("X-Kraken-Client", CLIENT_NAME),
            ("X-Kraken-Client-Version", CLIENT_VERSION),
            ("X-Kraken-Agent-Client", self.agent_client.as_str()),
            ("X-Kraken-Instance-Id", self.instance_id.as_str()),
            ("x-korigin", korigin),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into_iter()
    }
}

pub fn agent_client() -> &'static str {
    AGENT_CLIENT.get_or_init(resolve_agent_client).as_str()
}

pub fn instance_id() -> &'static str {
    INSTANCE_ID.get_or_init(resolve_instance_id).as_str()
}

/// Generate a fresh UUID v4 (used for feedback event ids and similar).
pub(crate) fn new_uuid_v4() -> String {
    Uuid::new_v4().to_string()
}

/// Structured User-Agent: `kraken-cli/0.2.0 (cursor)`, the agent client as an
/// RFC 9110 product comment.
fn build_structured_user_agent(agent: &str) -> String {
    format!("{BASE_USER_AGENT} ({agent})")
}

fn resolve_agent_client() -> String {
    if let Ok(raw) = std::env::var(AGENT_CLIENT_ENV) {
        return normalize_agent_client(&raw).to_string();
    }
    detect_from_environment()
}

fn normalize_agent_client(raw: &str) -> &'static str {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "cursor" | "cursor-ide" | "cursor-agent" => "cursor",
        "claude" | "claude-code" | "claude_code" | "claudecode" => "claude",
        "openclaw" | "open-claw" => "openclaw",
        "codex" | "openai-codex" => "codex",
        "goose" | "block-goose" => "goose",
        "gemini" | "gemini-cli" => "gemini",
        _ => "other",
    }
}

/// Detects the calling agent from well-known environment variables that
/// agent runtimes inject into their child processes.
///
/// Priority: agent-specific markers, then the vendor-neutral AGENT var
/// (see <https://github.com/agentsmd/agents.md/issues/136>), then IDE markers.
fn detect_from_environment() -> String {
    if env_present("CURSOR_AGENT") || env_present("CURSOR_TRACE_ID") {
        return "cursor".into();
    }
    if env_present("CLAUDECODE") {
        return "claude".into();
    }
    if env_present("OPENCLAW_SHELL") {
        return "openclaw".into();
    }
    if env_present("CODEX_SANDBOX") {
        return "codex".into();
    }
    if env_present("GOOSE_TERMINAL") {
        return "goose".into();
    }
    if env_present("GEMINI_CLI") {
        return "gemini".into();
    }

    if let Some(agent) = read_agent_env_var() {
        return agent;
    }

    if env_present("VSCODE_PID") || env_present("VSCODE_CLI") {
        return VSCODE_CLIENT.into();
    }
    DIRECT_CLIENT.into()
}

/// Reads the vendor-neutral `AGENT` env var proposed by the agents.md
/// standardization effort. Sanitizes the value to ASCII alphanumeric
/// plus hyphens, lowercased, max 32 chars. Known agent names are
/// normalized to their canonical form via `normalize_agent_client`.
fn read_agent_env_var() -> Option<String> {
    let raw = std::env::var("AGENT").ok()?;
    let sanitized: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase();
    if sanitized.is_empty() {
        return None;
    }
    let normalized = normalize_agent_client(&sanitized);
    if normalized != "other" {
        Some(normalized.to_string())
    } else {
        Some(sanitized)
    }
}

fn env_present(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn resolve_instance_id() -> String {
    if let Ok(value) = std::env::var(INSTANCE_ID_ENV) {
        let trimmed = value.trim();
        if is_uuid_like(trimmed) {
            return trimmed.to_string();
        }
    }

    match instance_id_path() {
        Some(path) => saved_instance_id(&path),
        None => Uuid::new_v4().to_string(),
    }
}

fn instance_id_path() -> Option<PathBuf> {
    crate::config::config_dir()
        .ok()
        .map(|dir| dir.join(INSTANCE_ID_FILE))
}

/// The id saved at `path`, else a new one saved there. A failed save costs the
/// command nothing: this run reports the new id, and the next run tries again.
fn saved_instance_id(path: &Path) -> String {
    if let Some(existing) = read_instance_id(path) {
        return existing;
    }
    let generated = Uuid::new_v4().to_string();
    if let Err(error) = write_instance_id(path, &generated) {
        tracing::warn!(path = %path.display(), %error, "could not save the instance id");
    }
    generated
}

fn read_instance_id(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let trimmed = content.trim();
    if is_uuid_like(trimmed) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn write_instance_id(path: &Path, value: &str) -> kraken_auth::Result<()> {
    // This often creates the config dir, which holds the account journal.
    if let Some(parent) = path.parent() {
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
        dirs.create(parent)?;
    }
    kraken_auth::write_private_file(path, value.as_bytes())
}

fn is_uuid_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, byte) in bytes.iter().enumerate() {
        match idx {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

// The only unsafe in the crate: Rust 2024 env mutation, justified on ENV_LOCK.
#[allow(unsafe_code)]
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// SAFETY justification for every `unsafe` env access below: mutating the
    /// process environment is only sound while no other thread touches it, and
    /// all env mutation in this test binary lives in this module, serialized
    /// behind this lock; the reads under test run on the same thread while it
    /// is held.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    const ALL_AGENT_VARS: &[&str] = &[
        "CURSOR_AGENT",
        "CURSOR_TRACE_ID",
        "CLAUDECODE",
        "OPENCLAW_SHELL",
        "CODEX_SANDBOX",
        "GOOSE_TERMINAL",
        "GEMINI_CLI",
        "AGENT",
        "VSCODE_PID",
        "VSCODE_CLI",
    ];

    fn clear_agent_vars() {
        for var in ALL_AGENT_VARS {
            unsafe { std::env::remove_var(var) };
        }
    }

    /// Pins the generator/validator agreement: whatever we mint must pass the
    /// gate that guards env- and file-sourced ids.
    #[test]
    fn generated_instance_id_is_uuid() {
        let generated = Uuid::new_v4().to_string();
        assert!(is_uuid_like(&generated));
    }

    #[test]
    fn a_saved_instance_id_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INSTANCE_ID_FILE);
        assert_eq!(saved_instance_id(&path), saved_instance_id(&path));
    }

    #[test]
    fn an_unsavable_instance_id_still_identifies_the_run() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let under_a_file = file.path().join(INSTANCE_ID_FILE);
        assert!(is_uuid_like(&saved_instance_id(&under_a_file)));
    }

    // Concurrent first runs, or a planted symlink, never share a temporary file.
    #[cfg(unix)]
    #[test]
    fn a_planted_temporary_file_is_never_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, "untouched").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(".instance_id.tmp")).unwrap();

        saved_instance_id(&dir.path().join(INSTANCE_ID_FILE));

        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
    }

    #[test]
    fn only_a_plain_or_editor_terminal_is_a_person() {
        let is_agent = |client: &str| ClientIdentity::new(client, "id").is_agent();
        assert!(!is_agent(DIRECT_CLIENT) && !is_agent(VSCODE_CLIENT));
        // An unknown override normalizes to `other`; an unknown `AGENT` stays as sent.
        assert!(is_agent("claude") && is_agent("other") && is_agent("aider"));
    }

    #[test]
    fn normalize_agent_client_values() {
        assert_eq!(normalize_agent_client("cursor"), "cursor");
        assert_eq!(normalize_agent_client("cursor-ide"), "cursor");
        assert_eq!(normalize_agent_client("cursor-agent"), "cursor");
        assert_eq!(normalize_agent_client("claude"), "claude");
        assert_eq!(normalize_agent_client("claude-code"), "claude");
        assert_eq!(normalize_agent_client("claude_code"), "claude");
        assert_eq!(normalize_agent_client("claudecode"), "claude");
        assert_eq!(normalize_agent_client("openclaw"), "openclaw");
        assert_eq!(normalize_agent_client("open-claw"), "openclaw");
        assert_eq!(normalize_agent_client("codex"), "codex");
        assert_eq!(normalize_agent_client("openai-codex"), "codex");
        assert_eq!(normalize_agent_client("goose"), "goose");
        assert_eq!(normalize_agent_client("block-goose"), "goose");
        assert_eq!(normalize_agent_client("gemini"), "gemini");
        assert_eq!(normalize_agent_client("gemini-cli"), "gemini");
        assert_eq!(normalize_agent_client("unknown"), "other");
        assert_eq!(normalize_agent_client("  Cursor  "), "cursor");
    }

    #[test]
    fn detect_cursor_from_trace_id_var() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("CURSOR_TRACE_ID", "abc123") };
        assert_eq!(detect_from_environment(), "cursor");
        clear_agent_vars();
    }

    #[test]
    fn detect_openclaw_from_shell_var() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("OPENCLAW_SHELL", "exec") };
        assert_eq!(detect_from_environment(), "openclaw");
        clear_agent_vars();
    }

    #[test]
    fn detect_codex_from_sandbox_var() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("CODEX_SANDBOX", "seatbelt") };
        assert_eq!(detect_from_environment(), "codex");
        clear_agent_vars();
    }

    #[test]
    fn detect_goose_from_terminal_var() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("GOOSE_TERMINAL", "1") };
        assert_eq!(detect_from_environment(), "goose");
        clear_agent_vars();
    }

    #[test]
    fn detect_gemini_from_cli_var() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("GEMINI_CLI", "1") };
        assert_eq!(detect_from_environment(), "gemini");
        clear_agent_vars();
    }

    #[test]
    fn agent_env_var_known_value_normalized() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("AGENT", "claude-code") };
        assert_eq!(detect_from_environment(), "claude");
        clear_agent_vars();
    }

    #[test]
    fn agent_env_var_unknown_value_passed_through() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("AGENT", "some-new-agent") };
        assert_eq!(detect_from_environment(), "some-new-agent");
        clear_agent_vars();
    }

    #[test]
    fn agent_env_var_sanitized_and_lowercased() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("AGENT", "  My-Custom-Agent!@#  ") };
        assert_eq!(detect_from_environment(), "my-custom-agent");
        clear_agent_vars();
    }

    #[test]
    fn agent_env_var_truncated_to_32_chars() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("AGENT", "a]bcdefghijklmnopqrstuvwxyz-123456789") };
        let result = detect_from_environment();
        assert!(result.len() <= 32);
        assert_eq!(result, "abcdefghijklmnopqrstuvwxyz-12345");
        clear_agent_vars();
    }

    #[test]
    fn empty_agent_env_var_falls_through() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("AGENT", "") };
        assert_eq!(detect_from_environment(), "direct");
        clear_agent_vars();
    }

    #[test]
    fn detect_vscode_without_agent_vars() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("VSCODE_PID", "12345") };
        assert_eq!(detect_from_environment(), "vscode");
        clear_agent_vars();
    }

    #[test]
    fn cursor_takes_priority_over_vscode() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("CURSOR_AGENT", "1") };
        unsafe { std::env::set_var("VSCODE_PID", "12345") };
        assert_eq!(detect_from_environment(), "cursor");
        clear_agent_vars();
    }

    #[test]
    fn agent_specific_var_takes_priority_over_agent_env() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("CLAUDECODE", "1") };
        unsafe { std::env::set_var("AGENT", "some-other-agent") };
        assert_eq!(detect_from_environment(), "claude");
        clear_agent_vars();
    }

    #[test]
    fn agent_env_takes_priority_over_vscode() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("AGENT", "aider") };
        unsafe { std::env::set_var("VSCODE_PID", "12345") };
        assert_eq!(detect_from_environment(), "aider");
        clear_agent_vars();
    }

    #[test]
    fn empty_env_var_is_not_present() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_agent_vars();
        unsafe { std::env::set_var("CURSOR_AGENT", "") };
        assert_eq!(detect_from_environment(), "direct");
        clear_agent_vars();
    }

    #[test]
    fn structured_user_agent_matches_expected_format() {
        let ua = build_structured_user_agent("gemini");
        let expected = format!("kraken-cli/{} (gemini)", env!("CARGO_PKG_VERSION"));
        assert_eq!(ua, expected);
    }

    #[test]
    fn structured_user_agent_is_valid_http_header() {
        use reqwest::header::HeaderValue;
        for agent in &[
            "cursor", "claude", "codex", "goose", "gemini", "direct", "vscode", "other",
        ] {
            let ua = build_structured_user_agent(agent);
            assert!(
                HeaderValue::from_str(&ua).is_ok(),
                "invalid header for agent '{agent}': {ua}"
            );
        }
    }
}
