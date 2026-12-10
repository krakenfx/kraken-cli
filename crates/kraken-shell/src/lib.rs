//! The `kraken-shell` front-end: read a line, parse it with the same clap tree
//! the one-shot CLI uses, and dispatch it through the same engine — so a
//! command cannot mean one thing typed and another at a prompt.

use history::{add_history, history_entry, history_file, load_history, save_history};
use kraken_app::{
    AppContext, config, dispatch,
    errors::{KrakenError, Result},
    output::{OutputFormat, render_error},
};
use prompt::scope_prompt;
use rustyline::{DefaultEditor, error::ReadlineError};
use words::{ShellSyntaxError, shell_words};

mod cli;
mod history;
mod prompt;
mod words;
pub use cli::main;

/// Run the interactive shell session.
pub async fn run(ctx: &AppContext) -> Result<()> {
    let history_path = history_file()?;
    let mut rl = DefaultEditor::new()
        .map_err(|e| KrakenError::Config(format!("Failed to initialize shell: {e}")))?;

    load_history(&mut rl, &history_path);

    println!("Kraken CLI interactive shell. Type 'help' or 'exit'.");
    println!();

    // Global tracing cannot change mid-session, so explain ignored flags once.
    let mut logging_flag_notice_shown = false;

    let prompt = scope_prompt(ctx);
    loop {
        // `readline` blocks its thread, and the editor it borrows is not
        // `Send`. Moving both into `spawn_blocking` keeps the runtime free
        // during the wait and keeps this future `Send` — every command shares
        // one future type through `Execute`, and the MCP host requires `Send`.
        let (line, editor) = {
            let prompt = prompt.clone();
            tokio::task::spawn_blocking(move || {
                let line = rl.readline(&prompt);
                (line, rl)
            })
            .await?
        };
        rl = editor;
        match line {
            Ok(line) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let words = match shell_words(line) {
                    Ok(words) => words,
                    // Kept out of the history too: an unparsed line cannot be redacted.
                    Err(error) => {
                        report_syntax_error(ctx.format, line, &error);
                        continue;
                    }
                };

                match line {
                    "exit" | "quit" => {
                        add_history(&mut rl, line);
                        break;
                    }
                    "help" => {
                        add_history(&mut rl, line);
                        print_shell_help();
                        continue;
                    }
                    _ => {}
                }

                let args = std::iter::once("kraken").chain(words.iter().map(String::as_str));

                // Only a global the line typed overrides the shell's resolved
                // value; an env var already shaped the shell at startup.
                let (cli, line_flags) = match kraken_app::Cli::parse_line(args.clone()) {
                    Ok(parsed) => parsed,
                    // A refusal stays out of the history: which word clap would
                    // have taken as a credential's value is unknown. `--help`
                    // and `--version` are answers, not refusals.
                    Err(error) => {
                        if !error.use_stderr() {
                            add_history(&mut rl, &history_entry(line, &words));
                        }
                        report_usage_error(ctx.format, args, &error);
                        continue;
                    }
                };
                add_history(&mut rl, &history_entry(line, &words));

                if !logging_flag_notice_shown
                    && (cli.globals.connection.verbose
                        || cli.globals.connection.log_format.is_some())
                {
                    eprintln!(
                        "note: logging is configured once when the shell starts; per-command \
                         --verbose/--log-format are ignored. Restart the shell with `-v \
                         --log-format <fmt>` or set RUST_LOG instead."
                    );
                    logging_flag_notice_shown = true;
                }
                // Read per line: `auth login` or `auth switch` may have changed them.
                let stored = config::stored_keys();
                let shell_ctx =
                    match AppContext::from_cli_with_fallback(&cli, ctx, line_flags, &stored) {
                        Ok(c) => c,
                        Err(e) => {
                            kraken_app::output::render_error(
                                cli.globals.interactive.output.unwrap_or(ctx.format),
                                &e,
                            );
                            continue;
                        }
                    };
                if let Some(command) = cli.command {
                    // Type-erased deliberately: the REPL dispatches lines, so
                    // this future and `dispatch`'s contain each other. Naming
                    // the concrete type would make it infinite (E0733); the
                    // `dyn` boundary cuts the cycle. Not `Send`, and it need
                    // not be: only the MCP host requires that, and the REPL is
                    // hosted by `dispatch` rather than living inside the tree
                    // the MCP path executes.
                    let dispatching: std::pin::Pin<Box<dyn Future<Output = Result<()>>>> =
                        Box::pin(dispatch(&shell_ctx, command));
                    if let Err(e) = dispatching.await {
                        kraken_app::output::render_error(shell_ctx.format, &e);
                    }
                }
            }
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => break,
            Err(e) => {
                eprintln!("Shell error: {e}");
                break;
            }
        }
    }

    if let Err(e) = save_history(&mut rl, &history_path) {
        eprintln!("note: the shell history was not saved: {e}");
    }
    Ok(())
}

fn print_shell_help() {
    println!("Available commands (same as CLI):");
    println!("  status, server-time, assets, pairs, ticker, ohlc, orderbook, ...");
    println!("  balance, trade-balance, open-orders, closed-orders, ...");
    println!("  order buy/sell, futures instruments/tickers, ...");
    println!("  auth set/show/test/reset, setup");
    println!("  exit / quit - Exit the shell");
    println!();
    println!("Use --help on any command for details.");
    println!(
        "Logging (--verbose/--log-format) is set once at startup; restart the shell with `-v \
         --log-format <fmt>` or set RUST_LOG to change it."
    );
}

/// Under `-o json` a refused line still answers with one envelope on stdout,
/// as a one-shot run does.
fn report_syntax_error(session: OutputFormat, line: &str, error: &ShellSyntaxError) {
    // The tokenizer refused the line, so a whitespace split is the best scan of it.
    let args = std::iter::once("kraken").chain(line.split_whitespace());
    match refusal_format(session, args) {
        OutputFormat::Json => {
            render_error(
                OutputFormat::Json,
                &KrakenError::Validation(error.to_string()),
            );
        }
        OutputFormat::Table => eprintln!("error: {error}"),
    }
}

/// The line's own `-o` wins over the session's, as it does for an accepted
/// line.
fn refusal_format(
    session: OutputFormat,
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
) -> OutputFormat {
    kraken_app::usage::requested_format(args.into_iter().map(Into::into)).unwrap_or(session)
}

/// `--help` and `--version` print as text; a usage error is an envelope when
/// the line asked for JSON, or the session did and the line names no format.
fn report_usage_error(
    format: OutputFormat,
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
    error: &clap::Error,
) {
    if error.use_stderr() && refusal_format(format, args) == OutputFormat::Json {
        let message = kraken_app::usage::message(error);
        render_error(OutputFormat::Json, &KrakenError::Validation(message));
    } else {
        eprintln!("{error}");
    }
}
