//! The shell history: owner-only on disk, and never holding a credential.

use crate::words::join_words;
use kraken_app::{cli::is_credential_flag, errors::Result};
use rustyline::{DefaultEditor, error::ReadlineError};
use std::path::{Path, PathBuf};

const REDACTED: &str = "***";

pub(crate) fn history_file() -> Result<PathBuf> {
    let dir = kraken_app::config::config_dir()?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("history"))
}

/// A first run has no history file yet; anything else is worth a warning.
pub(crate) fn load_history(rl: &mut DefaultEditor, path: &Path) {
    match rl.load_history(path) {
        Ok(()) => {}
        Err(ReadlineError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "shell history not loaded"),
    }
}

pub(crate) fn add_history(rl: &mut DefaultEditor, entry: &str) {
    if let Err(e) = rl.add_history_entry(entry) {
        eprintln!("note: this line was not added to the shell history: {e}");
    }
}

/// Owner-only before anything is written, so no window exposes the history.
pub(crate) fn save_history(rl: &mut DefaultEditor, path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    rl.save_history(path).map_err(std::io::Error::other)
}

/// An empty or dash-led credential value can leave the real secret in the next
/// word, as in `--api-key= KEY` or `--api-key=--x KEY`.
fn strands_secret(value: &str) -> bool {
    value.is_empty() || value.starts_with('-')
}

/// A line as the history keeps it: each credential's value is `***`, and so is
/// the next word when that value can strand the secret ([`strands_secret`]).
pub(crate) fn history_entry(line: &str, words: &[String]) -> String {
    let mut kept = Vec::with_capacity(words.len());
    let mut credential_follows = false;
    for word in words {
        if std::mem::take(&mut credential_follows) {
            credential_follows = strands_secret(word);
            kept.push(REDACTED.to_owned());
            continue;
        }
        let flag = word.strip_prefix("--");
        match flag.map(|flag| flag.split_once('=')) {
            Some(Some((name, value))) if is_credential_flag(name) => {
                credential_follows = strands_secret(value);
                kept.push(format!("--{name}={REDACTED}"));
            }
            Some(None) if flag.is_some_and(is_credential_flag) => {
                credential_follows = true;
                kept.push(word.clone());
            }
            _ => kept.push(word.clone()),
        }
    }
    if kept == words {
        line.to_owned()
    } else {
        join_words(&kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::shell_words;
    use proptest::prelude::*;

    #[test]
    fn a_credential_value_never_reaches_the_history() {
        let lines = [
            (
                "balance --api-key k1 --api-secret s3cr3t",
                "balance --api-key *** --api-secret ***",
            ),
            ("balance --api-secret=s3cr3t", "balance --api-secret=***"),
            (
                "order buy BTCUSD 1 --otp 123456",
                "order buy BTCUSD 1 --otp ***",
            ),
            (
                "auth set --futures-api-key k2 --futures-api-secret 's3 cr3t'",
                "auth set --futures-api-key *** --futures-api-secret ***",
            ),
            // An empty value can strand the secret, so the next word goes too, even a flag.
            (
                r#"balance --api-key '' --api-secret "s3 cr3t" """#,
                r#"balance --api-key *** *** *** """#,
            ),
        ];
        for (typed, kept) in lines {
            assert_eq!(history_entry(typed, &shell_words(typed).unwrap()), kept);
        }
    }

    /// Lines clap accepts: after `--` the flags are positionals, and an empty
    /// `=` value leaves the next word to a positional.
    #[test]
    fn a_secret_misplaced_after_a_credential_flag_is_redacted_too() {
        let lines = [
            (
                "ticker -- --api-key --api-secret s3cr3t",
                "ticker -- --api-key *** ***",
            ),
            ("ticker --api-key -- s3cr3t", "ticker --api-key *** ***"),
            ("ticker --api-key= s3cr3t", "ticker --api-key=*** ***"),
            ("ticker --api-key=--x s3cr3t", "ticker --api-key=*** ***"),
            ("ticker --otp -s3cr3t BTCUSD", "ticker --otp *** ***"),
        ];
        for (typed, kept) in lines {
            assert_eq!(history_entry(typed, &shell_words(typed).unwrap()), kept);
        }
    }

    #[test]
    fn a_line_without_a_credential_is_kept_as_typed() {
        for line in [
            "ticker \"XBT USD\"  --verbose",
            "balance --api-secret-file ./secret.txt",
        ] {
            assert_eq!(history_entry(line, &shell_words(line).unwrap()), line);
        }
    }

    const SECRET: &str = "S3CR3T";

    fn filler() -> impl Strategy<Value = Vec<String>> {
        prop::sample::select(vec![
            "ticker",
            "workspace",
            "list",
            "BTCUSD",
            "--yes",
            "-o",
            "json",
            "--",
            "-",
            "-x",
            "--workspace=w",
            "--api-secret-file",
            "two words",
            "",
        ])
        .prop_map(|word| vec![word.to_owned()])
    }

    fn credential_flag() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "api-key",
            "api-secret",
            "otp",
            "spot-api-key",
            "spot-api-secret",
            "futures-api-key",
            "futures-api-secret",
        ])
        .prop_map(|name| format!("--{name}"))
    }

    /// A credential typed in any shape: its value right after the flag, after
    /// dash-led words the flag might have taken instead, or inline after `=`.
    fn credential_use() -> impl Strategy<Value = Vec<String>> {
        let dash_led = prop::sample::select(vec!["--", "-", "--yes", "-x", "--api-key"])
            .prop_map(str::to_owned);
        let secret = prop::sample::select(vec!["", "-", "--", "="])
            .prop_map(|prefix| format!("{prefix}{SECRET}"));
        prop_oneof![
            (
                credential_flag(),
                prop::collection::vec(dash_led, 0..3),
                secret.clone()
            )
                .prop_map(|(flag, between, secret)| {
                    std::iter::once(flag)
                        .chain(between)
                        .chain([secret])
                        .collect()
                }),
            (credential_flag(), secret.clone())
                .prop_map(|(flag, secret)| vec![format!("{flag}={secret}")]),
            (credential_flag(), secret).prop_map(|(flag, secret)| vec![format!("{flag}="), secret]),
        ]
    }

    proptest! {
        #[test]
        fn no_credential_shape_keeps_the_secret(
            parts in prop::collection::vec(prop_oneof![filler(), credential_use()], 1..8)
        ) {
            let words: Vec<String> = parts.concat();
            let entry = history_entry(&join_words(&words), &words);
            prop_assert!(!entry.contains(SECRET), "{entry}");
        }
    }
}
