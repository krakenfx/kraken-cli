//! A one-time line asking a person to star the GitHub repository.
//!
//! GitHub's Terms of Service keep a star ask away from agents and automation,
//! so only a person at a terminal sees it, once, after a demo command worked.

use kraken_app::{config, output::OutputFormat, telemetry::ClientIdentity};
use kraken_contract::{command::Command, explain::ExplainCommand};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

const STAR_LINE: &str =
    "Like kraken-cli? Star us on GitHub: https://github.com/krakenfx/kraken-cli";
const MARKER_FILE: &str = "star-line-shown";

/// The commands after which a person has seen the CLI do something worth a
/// star.
pub(crate) fn follows(command: &Command) -> bool {
    matches!(
        command,
        Command::Playground(_) | Command::Explain(ExplainCommand::Pnl(_))
    )
}

/// Print the line to stderr once per user, after a successful run.
pub(crate) fn offer(format: OutputFormat, identity: &ClientIdentity) {
    // A run nobody watches, or whose output cannot be flushed, keeps the one
    // showing for later.
    if !Audience::detect(format, identity).is_person() {
        return;
    }
    if let Err(error) = io::stdout().flush() {
        tracing::debug!(%error, "star line held back: stdout did not flush");
        return;
    }
    if let Some(marker) = Marker::in_config_dir() {
        show_once(&marker, &mut io::stderr());
    }
}

/// Claims before printing, so a run that cannot record the showing never
/// prints and concurrent runs print once; a failed print still counts as shown.
fn show_once(marker: &Marker, out: &mut impl Write) {
    if marker.claim()
        && let Err(error) = writeln!(out, "{STAR_LINE}")
    {
        tracing::debug!(%error, "star line not printed");
    }
}

#[derive(Clone, Copy, Debug)]
struct Audience {
    format: OutputFormat,
    stdout_is_terminal: bool,
    stderr_is_terminal: bool,
    in_ci: bool,
    is_agent: bool,
}

impl Audience {
    fn detect(format: OutputFormat, identity: &ClientIdentity) -> Self {
        Self {
            format,
            stdout_is_terminal: io::stdout().is_terminal(),
            stderr_is_terminal: io::stderr().is_terminal(),
            in_ci: config::in_ci(),
            is_agent: identity.is_agent(),
        }
    }

    /// MCP holds by construction: `kraken-mcp` never runs this binary. The line
    /// goes to stderr, so a redirected stderr would only bury it in a log.
    fn is_person(self) -> bool {
        self.stdout_is_terminal
            && self.stderr_is_terminal
            && !self.in_ci
            && self.format != OutputFormat::Json
            && !self.is_agent
    }
}

/// Where this user's one showing is recorded.
struct Marker(PathBuf);

impl Marker {
    /// The config directory, not the cache, so clearing caches never shows the
    /// line again.
    fn in_config_dir() -> Option<Self> {
        match config::config_dir() {
            Ok(dir) => Some(Self(dir.join(MARKER_FILE))),
            Err(error) => {
                tracing::debug!(%error, "star line not shown: no config directory");
                None
            }
        }
    }

    /// True only for the run that creates the marker.
    fn claim(&self) -> bool {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.0)
        {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => {
                tracing::debug!(path = %self.0.display(), %error, "star line not recorded, so not shown");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person() -> Audience {
        Audience {
            format: OutputFormat::Table,
            stdout_is_terminal: true,
            stderr_is_terminal: true,
            in_ci: false,
            is_agent: false,
        }
    }

    fn fresh_marker(dir: &tempfile::TempDir) -> Marker {
        Marker(dir.path().join(MARKER_FILE))
    }

    fn printed(marker: &Marker) -> String {
        let mut out = Vec::new();
        show_once(marker, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn any_one_failed_condition_keeps_the_line_from_a_person() {
        assert!(person().is_person());
        for watcher in [
            Audience {
                format: OutputFormat::Json,
                ..person()
            },
            Audience {
                stdout_is_terminal: false,
                ..person()
            },
            Audience {
                stderr_is_terminal: false,
                ..person()
            },
            Audience {
                in_ci: true,
                ..person()
            },
            Audience {
                is_agent: true,
                ..person()
            },
        ] {
            assert!(!watcher.is_person(), "{watcher:?}");
        }
    }

    #[test]
    fn a_person_sees_the_exact_line_once() {
        let dir = tempfile::tempdir().unwrap();
        let marker = fresh_marker(&dir);
        assert_eq!(printed(&marker), format!("{STAR_LINE}\n"));
        assert_eq!(printed(&marker), "");
    }

    #[test]
    fn an_unrecordable_showing_is_never_printed() {
        let dir = tempfile::tempdir().unwrap();
        let marker = Marker(dir.path().join("missing").join(MARKER_FILE));
        assert_eq!(printed(&marker), "");
    }

    #[test]
    fn only_playground_and_explain_pnl_lead_to_the_line() {
        use clap::Parser;
        let command = |argv: &[&str]| {
            kraken_app::Cli::try_parse_from(argv)
                .unwrap()
                .command
                .unwrap()
        };
        assert!(follows(&command(&["kraken", "playground"])));
        assert!(follows(&command(&["kraken", "explain", "pnl"])));
        assert!(!follows(&command(&["kraken", "ticker", "BTCUSD"])));
        assert!(!follows(&command(&["kraken", "session", "show"])));
    }
}
