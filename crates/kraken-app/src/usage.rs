//! A command line clap refused, as the `validation` envelope `-o json`
//! promises. Shared so each command-line front end refuses a line alike.

use crate::output::OutputFormat;
use clap::{CommandFactory as _, ValueEnum as _};
use std::{ffi::OsString, iter::Peekable};

/// Clap id of the global `-o`/`--output` argument.
const OUTPUT_ARG_ID: &str = "output";

/// clap's whole diagnostic body on one line, so a multi-line one survives,
/// without the usage footer or the `error: ` that `Validation`'s Display adds
/// again.
pub fn message(err: &clap::Error) -> String {
    let rendered = err.render().to_string();
    let body = rendered
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    body.strip_prefix("error: ").unwrap_or(&body).to_owned()
}

/// Whether a refused line asked for `-o json`.
pub fn wants_json(args: impl IntoIterator<Item = OsString>) -> bool {
    requested_format(args) == Some(OutputFormat::Json)
}

/// Recover the format a refused line asked for, `None` when it has no `-o`.
/// Clap's `ignore_errors` discards later arguments, so walk the command's
/// option grammar without running its value parsers.
pub fn requested_format(args: impl IntoIterator<Item = OsString>) -> Option<OutputFormat> {
    requested_format_in(crate::Cli::command(), args)
}

/// [`requested_format`] over any grammar, so a synthetic one can pin the scan.
fn requested_format_in(
    mut root: clap::Command,
    args: impl IntoIterator<Item = OsString>,
) -> Option<OutputFormat> {
    root.build();
    let mut scope = &root;
    let mut inherited = None;
    let mut local = None;
    let mut args = args.into_iter().skip(1).peekable();

    while let Some(raw) = args.next() {
        let Some(word) = raw.to_str() else { continue };
        if word == "--" {
            break;
        }
        // Clap's generated `help` tree carries no globals; stay in the parent scope.
        if let Some(subcommand) = scope.find_subcommand(word).filter(|subcommand| {
            subcommand
                .get_arguments()
                .any(|option| option.get_id() == OUTPUT_ARG_ID)
        }) {
            scope = subcommand;
            inherited = local.take().or(inherited);
            continue;
        }
        let Some((option, attached)) = find_value_option(scope, word) else {
            continue;
        };
        // Clap ends an option at its attached value, whatever its arity.
        let separate = match attached {
            Some(_) => None,
            None => take_values(&option, &mut args),
        };
        if option.get_id() != OUTPUT_ARG_ID {
            continue;
        }
        let value = match &separate {
            Some(value) => value.to_str(),
            None => attached.as_deref(),
        };
        if let Some(format) = value.and_then(|value| OutputFormat::from_str(value, false).ok()) {
            // A child overrides an inherited global. Within one scope, duplicate
            // options are an error, so keep the existing JSON recovery if either
            // value requested it.
            local = Some(if local == Some(OutputFormat::Json) {
                OutputFormat::Json
            } else {
                format
            });
        }
    }
    local.or(inherited)
}

/// Consume the words clap binds to `option` as separate values, returning the
/// last.
fn take_values(
    option: &clap::Arg,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Option<OsString> {
    if option.is_require_equals_set() {
        return None;
    }
    let max = option.get_num_args().map_or(0, |range| range.max_values());
    let mut last = None;
    for _ in 0..max {
        let Some(value) = args.next_if(|value| {
            option.is_allow_hyphen_values_set()
                || value == "-"
                || !value.as_encoded_bytes().starts_with(b"-")
        }) else {
            break;
        };
        last = Some(value);
    }
    last
}

/// A short cluster ends at its first value-taking option. Owned, so the
/// signature needs no lifetimes; it only runs on the usage-error path.
fn find_value_option(scope: &clap::Command, word: &str) -> Option<(clap::Arg, Option<String>)> {
    if let Some(long) = word.strip_prefix("--") {
        let (name, attached) = long
            .split_once('=')
            .map_or((long, None), |(name, value)| (name, Some(value)));
        let option = scope.get_arguments().find(|option| {
            option.get_long() == Some(name)
                || option
                    .get_all_aliases()
                    .is_some_and(|aliases| aliases.contains(&name))
        })?;
        return option
            .get_action()
            .takes_values()
            .then(|| (option.clone(), attached.map(str::to_owned)));
    }

    let mut shorts = word.strip_prefix('-')?.chars();
    while let Some(short) = shorts.next() {
        let option = scope.get_arguments().find(|option| {
            option.get_short() == Some(short)
                || option
                    .get_all_short_aliases()
                    .is_some_and(|aliases| aliases.contains(&short))
        })?;
        if option.get_action().takes_values() {
            let suffix = shorts.as_str();
            return Some((
                option.clone(),
                (!suffix.is_empty()).then(|| suffix.strip_prefix('=').unwrap_or(suffix).to_owned()),
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{OUTPUT_ARG_ID, message, requested_format, requested_format_in, wants_json};
    use crate::output::OutputFormat;
    use clap::CommandFactory as _;

    fn argv(rest: &[&str]) -> Vec<std::ffi::OsString> {
        std::iter::once("kraken")
            .chain(rest.iter().copied())
            .map(std::ffi::OsString::from)
            .collect()
    }

    #[test]
    fn detects_json_in_every_spelling_and_position() {
        for form in [
            vec!["-o", "json"],
            vec!["--output", "json"],
            vec!["-o=json"],
            vec!["--output=json"],
            vec!["-ojson"],
            vec!["-vo", "json"],
            vec!["-vo=json"],
            vec!["-vojson"],
        ] {
            assert!(wants_json(argv(&form)), "form: {form:?}");
        }
        // After the offending argument — the position the clap reparse could not
        // recover.
        assert!(wants_json(argv(&[
            "ws",
            "add-order",
            "--order-type",
            "bogus",
            "-o",
            "json"
        ])));
    }

    #[test]
    fn absent_or_other_format_is_not_json() {
        assert!(!wants_json(argv(&[
            "ws",
            "add-order",
            "--order-type",
            "limit"
        ])));
        assert!(!wants_json(argv(&["-o", "table"])));
        // A "json" value belonging to another flag must not be read as `--output json`.
        assert!(!wants_json(argv(&["--symbol", "json"])));
    }

    #[test]
    fn a_subcommand_output_overrides_the_inherited_global() {
        assert!(!wants_json(argv(&[
            "-o",
            "json",
            "tape",
            "list",
            "--unknown",
            "-vo",
            "table",
        ])));
        assert!(wants_json(argv(&[
            "--output=table",
            "tape",
            "list",
            "--unknown",
            "-vojson",
        ])));
    }

    #[test]
    fn a_duplicate_output_in_one_scope_keeps_json() {
        assert!(wants_json(argv(&["tape", "list", "-ojson", "-otable"])));
    }

    #[test]
    fn output_after_the_option_terminator_is_a_positional() {
        assert!(!wants_json(argv(&["tape", "list", "--", "-vojson"])));
    }

    #[test]
    fn output_spelled_as_another_options_value_is_not_json() {
        assert!(!wants_json(argv(&["order", "buy", "--price", "-vojson"])));
        assert!(!wants_json(argv(&[
            "order",
            "buy",
            "--price",
            "--output=json",
        ])));
    }

    #[test]
    fn a_terminator_taken_as_a_hyphen_value_does_not_end_options() {
        assert!(wants_json(argv(&[
            "order", "buy", "--price", "--", "-vojson",
        ])));
    }

    #[test]
    fn a_hyphenated_output_value_is_still_read() {
        assert!(wants_json(argv(&["tape", "list", "--output", "-vojson"])));
    }

    /// Clap binds `-o` as `--price`'s value, so `json` is a stray positional
    /// and the usage error is not an `-o json` request.
    #[test]
    fn output_taken_as_a_hyphen_value_leaves_json_unrequested() {
        assert!(!wants_json(argv(&[
            "order", "buy", "--price", "-o", "json"
        ])));
    }

    /// Regression: an attached value completes an option in clap, whatever its
    /// arity, so `sub` is the subcommand.
    #[test]
    fn an_attached_value_ends_a_multi_value_option() {
        let grammar = || {
            clap::Command::new("t")
                .arg(
                    clap::Arg::new(OUTPUT_ARG_ID)
                        .short('o')
                        .long("output")
                        .global(true),
                )
                .arg(clap::Arg::new("pairs").long("pairs").num_args(1..=3))
                .subcommand(clap::Command::new("sub"))
        };
        let args = argv(&["-o", "json", "--pairs=a", "sub", "-o", "table"]);

        let matches = grammar().try_get_matches_from(&args).unwrap();
        let sub = matches.subcommand_matches("sub").unwrap();
        assert_eq!(sub.get_one::<String>(OUTPUT_ARG_ID).unwrap(), "table");
        assert_eq!(
            requested_format_in(grammar(), args),
            Some(OutputFormat::Table)
        );
    }

    #[test]
    fn a_line_without_output_requests_no_format() {
        assert_eq!(requested_format(argv(&["tape", "list", "--bogus"])), None);
        assert_eq!(
            requested_format(argv(&["-o", "table", "tape", "list"])),
            Some(OutputFormat::Table)
        );
    }

    /// Clap's generated `help` tree has no global options, so the scan stays in
    /// the parent scope and still reads `-o json`.
    #[test]
    fn output_under_the_help_subcommand_is_json() {
        assert!(wants_json(argv(&["help", "-o", "json"])));
        assert!(wants_json(argv(&["help", "tape", "lst", "-o", "json"])));
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_argument_is_skipped_not_panicked_on() {
        // Regression: iterating env::args() (not args_os) would panic here. A non-UTF8
        // arg must be skipped, and a following `-o json` still detected.
        use std::os::unix::ffi::OsStringExt;
        let args = vec![
            std::ffi::OsString::from("kraken"),
            std::ffi::OsString::from_vec(vec![0xFF]),
            std::ffi::OsString::from("-o"),
            std::ffi::OsString::from("json"),
        ];
        assert!(wants_json(args));
    }

    #[test]
    fn the_message_keeps_the_diagnostic_and_drops_the_footer() {
        let err = crate::Cli::command()
            .try_get_matches_from(["kraken", "workspace", "list", "--bogus"])
            .unwrap_err();
        assert_eq!(message(&err), "unexpected argument '--bogus' found");
    }
}
