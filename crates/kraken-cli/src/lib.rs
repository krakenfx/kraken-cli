//! The one-shot `kraken <command>` front-end.
//!
//! The thinnest of the three adapters: parse argv with the engine's own clap
//! tree, hand the result to the engine, render what comes back, and turn it
//! into an exit code, offering a person the one-time star line after a demo
//! command. Every decision about what a command *means* lives in
//! [`kraken_app`].

// Tests assert with unwrap/panic by design; the workspace lints deny them elsewhere.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::panic))]

use clap::{
    Parser,
    error::{ContextKind, ContextValue, ErrorKind},
};
use kraken_app::{
    AppContext, Cli, config, errors::KrakenError, logging::LogConfig, output::OutputFormat,
    telemetry::ClientIdentity,
};
use std::process::{self, ExitCode};

mod star_line;

/// Exit status of a usage error, as clap reports one.
const USAGE_EXIT_CODE: u8 = 2;

/// Parse argv, run the one command it names, and return the process's exit
/// code.
///
/// Returns rather than exits so the caller can still drain its runtime on the
/// error path — a `process::exit` here would kill a mid-flight sink finalizer.
pub async fn run() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // Pre-command, nothing spawned yet — clap's own exit is safe here.
        Err(err) => exit_on_parse_error(err),
    };

    // Install the tracing subscriber once, before AppContext assembly (which
    // can emit warnings). Logs are JSON on stderr by default; a logging-init
    // failure never aborts the command.
    LogConfig::resolve(
        cli.globals.connection.log_format,
        cli.globals.connection.verbose,
    )
    .init();

    if cli.command.is_some() {
        kraken_app::update::announce(cli.globals.connection.no_update_check);
    }

    // Format is needed to render any error from context assembly, so resolve it
    // before the (consuming) command match below.
    let format = cli
        .globals
        .interactive
        .output
        .unwrap_or(OutputFormat::Table);

    // `-o json` promises JSON on stdout, so a missing subcommand gets an envelope,
    // not the help text.
    if cli.command.is_none() && format == OutputFormat::Json {
        kraken_app::output::render_error(
            format,
            &KrakenError::Validation(
                "a subcommand is required; run `kraken --help` to list them".to_owned(),
            ),
        );
        return ExitCode::from(USAGE_EXIT_CODE);
    }

    let identity = ClientIdentity::detect();
    let ctx = match AppContext::from_cli(&cli, identity.clone(), &config::stored_keys()) {
        Ok(ctx) => ctx,
        Err(e) => {
            kraken_app::output::render_error(format, &e);
            return ExitCode::FAILURE;
        }
    };

    let offers_star_line = cli.command.as_ref().is_some_and(star_line::follows);
    match kraken_app::run(&ctx, cli).await {
        Ok(()) => {
            if offers_star_line {
                star_line::offer(ctx.format, &identity);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            kraken_app::output::render_error(ctx.format, &e);
            ExitCode::FAILURE
        }
    }
}

/// Subcommands that left `kraken`, and what to run instead, so a command or an
/// MCP client config from an older release gets a way forward.
const MOVED_SUBCOMMANDS: &[(&str, &str)] = &[
    (
        "mcp",
        "`kraken mcp` is now the `kraken-mcp` binary: point your MCP client at `kraken-mcp`. `-s` \
         and `--allow-dangerous` work as before; pass API keys as KRAKEN_API_KEY and \
         KRAKEN_API_SECRET",
    ),
    (
        "shell",
        "`kraken shell` is now the `kraken-shell` binary: run `kraken-shell`. Pass API keys as \
         KRAKEN_API_KEY and KRAKEN_API_SECRET, or store them with `kraken auth set`",
    ),
];

/// The way forward for an unrecognized subcommand that used to exist.
fn moved_subcommand_hint(err: &clap::Error) -> Option<&'static str> {
    if err.kind() != ErrorKind::InvalidSubcommand {
        return None;
    }
    let Some(ContextValue::String(name)) = err.get(ContextKind::InvalidSubcommand) else {
        return None;
    };
    MOVED_SUBCOMMANDS
        .iter()
        .find(|(old, _)| old == name)
        .map(|(_, hint)| *hint)
}

/// Render a clap parse failure and exit. `--help`/`--version` print normally
/// (exit 0); a real usage error becomes a JSON error envelope when `-o json`
/// was requested — keeping the JSON-or-JSON-error contract for automation —
/// otherwise clap's standard human message.
fn exit_on_parse_error(mut err: clap::Error) -> ! {
    let moved = moved_subcommand_hint(&err);
    if let Some(hint) = moved {
        err.insert(
            ContextKind::Suggested,
            ContextValue::StyledStrs(vec![hint.into()]),
        );
    }
    if err.use_stderr() && kraken_app::usage::wants_json(std::env::args_os()) {
        let message = kraken_app::usage::message(&err);
        // The tip sits below the blank line the body stops at, so it is added back
        // here.
        let message = match moved {
            Some(hint) => format!("{message}; {hint}"),
            None => message,
        };
        kraken_app::output::render_error(OutputFormat::Json, &KrakenError::Validation(message));
        process::exit(USAGE_EXIT_CODE.into());
    }
    err.exit();
}
