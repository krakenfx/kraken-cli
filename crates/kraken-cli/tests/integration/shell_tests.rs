//! `kraken-shell` end to end: lines piped to the real REPL.

use super::common::{config_dir_in, kraken_shell_in};
use predicates::prelude::*;

const CREATE: &str = "workspace create --capital 100 --mode paper --fee-rate 0.001";

fn run_lines(home: &tempfile::TempDir, lines: &[&str]) -> assert_cmd::assert::Assert {
    run_lines_with(home, &[], lines)
}

fn run_lines_with(
    home: &tempfile::TempDir,
    args: &[&str],
    lines: &[&str],
) -> assert_cmd::assert::Assert {
    kraken_shell_in(home)
        .args(args)
        .write_stdin(
            lines
                .iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>(),
        )
        .assert()
        .success()
}

fn workspace_exists(home: &tempfile::TempDir, name: &str) -> bool {
    config_dir_in(home).join("workspaces").join(name).exists()
}

fn history(home: &tempfile::TempDir) -> String {
    std::fs::read_to_string(config_dir_in(home).join("history")).unwrap()
}

#[test]
fn a_malformed_line_runs_nothing_and_stays_out_of_the_history() {
    let home = tempfile::tempdir().unwrap();
    run_lines(
        &home,
        &[
            &format!("{CREATE} quoted --currency \"USD"),
            &format!("{CREATE} single --currency 'USD"),
            &format!("{CREATE} escaped\\"),
            &format!("{CREATE} after"),
        ],
    )
    .stderr(predicate::str::contains("error: unclosed double quote"))
    .stderr(predicate::str::contains("error: unclosed single quote"))
    .stderr(predicate::str::contains("error: trailing backslash"));

    for refused in ["quoted", "single", "escaped"] {
        assert!(!workspace_exists(&home, refused), "{refused}");
    }
    assert!(workspace_exists(&home, "after"), "the prompt stays usable");
    let created: Vec<_> = history(&home)
        .lines()
        .filter(|line| line.starts_with(CREATE))
        .map(str::to_owned)
        .collect();
    assert_eq!(created, [format!("{CREATE} after")]);
}

#[test]
fn whitespace_around_a_line_is_neither_an_argument_nor_history() {
    let home = tempfile::tempdir().unwrap();
    run_lines(&home, &[&format!("  {CREATE} padded\u{a0}  ")]);

    assert!(workspace_exists(&home, "padded"));
    assert!(
        history(&home)
            .lines()
            .any(|line| line == format!("{CREATE} padded"))
    );
}

/// A credential flag can take the next flag as its value, leaving the secret
/// as a stray word: only a line clap accepted is recorded.
#[test]
fn a_line_clap_refuses_stays_out_of_the_history() {
    let home = tempfile::tempdir().unwrap();
    run_lines(
        &home,
        &[
            "workspace list --api-key --api-secret s3cr3tA",
            "workspace list --otp -- s3cr3tB",
            "workspace list --api-key=--api-secret s3cr3tC",
            "workspace list",
        ],
    )
    .stderr(predicate::str::contains("unexpected argument"));

    let history = history(&home);
    assert!(!history.contains("s3cr3t"), "{history}");
    assert!(history.lines().any(|line| line == "workspace list"));
}

/// The one-shot CLI refuses `workspace list ''`; the REPL used to drop the
/// empty word and run the bare command.
#[test]
fn an_explicitly_empty_argument_is_refused_and_stays_out_of_the_history() {
    let home = tempfile::tempdir().unwrap();
    run_lines(
        &home,
        &[
            "workspace list '' -o json",
            "workspace list \"\" -o json",
            "workspace list",
        ],
    )
    .stdout(predicate::str::contains("\"error\":\"validation\"").count(2))
    .stdout(predicate::str::contains("unexpected argument '' found").count(2));

    let history = history(&home);
    assert!(!history.contains("''"), "{history}");
    assert!(!history.contains("\"\""), "{history}");
    assert!(history.lines().any(|line| line == "workspace list"));
}

/// `--help` is an answer, not a refusal: Up recalls it, redacted.
#[test]
fn a_help_line_is_kept_in_the_history() {
    let home = tempfile::tempdir().unwrap();
    run_lines(
        &home,
        &[
            "workspace list --api-key s3cr3t --help",
            "workspace list --bogus",
        ],
    );

    let history = history(&home);
    assert!(
        history
            .lines()
            .any(|line| line == "workspace list --api-key *** --help")
    );
    assert!(!history.contains("s3cr3t"), "{history}");
    assert!(!history.contains("--bogus"), "{history}");
}

fn envelopes(output: &[u8]) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(output)
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn under_json_a_refused_line_answers_with_a_validation_envelope() {
    let home = tempfile::tempdir().unwrap();
    let output = run_lines_with(
        &home,
        &["-o", "json"],
        &[
            "workspace list --bogus",
            "workspace list \"unclosed",
            "workspace list",
        ],
    )
    .get_output()
    .clone();

    let envelopes = envelopes(&output.stdout);
    assert_eq!(
        envelopes[..2],
        [
            serde_json::json!({
                "error": "validation",
                "message": "Validation error: unexpected argument '--bogus' found"
            }),
            serde_json::json!({
                "error": "validation",
                "message": "Validation error: unclosed double quote"
            }),
        ]
    );
    assert_eq!(envelopes[2]["type"], "list", "the session goes on");
}

#[test]
fn a_line_asking_for_json_gets_its_usage_error_as_an_envelope() {
    let home = tempfile::tempdir().unwrap();
    let output = run_lines(&home, &["workspace list -o json --bogus"])
        .get_output()
        .clone();

    assert_eq!(envelopes(&output.stdout)[0]["error"], "validation");
}

#[test]
fn a_line_asking_for_json_gets_its_syntax_error_as_an_envelope() {
    let home = tempfile::tempdir().unwrap();
    let output = run_lines(&home, &["workspace list -o json \"unclosed"])
        .get_output()
        .clone();

    assert_eq!(
        envelopes(&output.stdout)[0]["message"],
        "Validation error: unclosed double quote"
    );
}

#[test]
fn a_line_asking_for_a_table_overrides_a_json_session_for_its_usage_error() {
    let home = tempfile::tempdir().unwrap();
    let output = run_lines_with(&home, &["-o", "json"], &["workspace list -o table --bogus"])
        .stderr(predicate::str::contains("unexpected argument"))
        .get_output()
        .clone();

    assert!(envelopes(&output.stdout).is_empty());
}

#[test]
fn an_unreadable_history_is_reported_and_a_missing_one_is_not() {
    let home = tempfile::tempdir().unwrap();
    run_lines(&home, &["exit"]).stderr(predicate::str::contains("shell history not loaded").not());

    let history = config_dir_in(&home).join("history");
    std::fs::remove_file(&history).unwrap();
    std::fs::create_dir(&history).unwrap();
    run_lines(&home, &["exit"]).stderr(predicate::str::contains("shell history not loaded"));
}
