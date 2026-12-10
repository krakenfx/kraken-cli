//! The CLI command tree. Every leaf fulfils [`Execute`], reachable only through
//! the entry points in [`executor`], which judge each invocation first.

use crate::{cli::AppContext, errors::Result, output::CommandOutput};

/// The leaf hook, not an entry point: the executor judges first. A leaf reuses
/// another's `execute` only within its own scope, so an invocation gets one
/// gate decision; work in another scope goes back through the executor.
pub(crate) trait Execute {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput>;

    /// A property of the invocation, not its outcome: the render-free MCP path
    /// asks before execution, having nowhere to put a stream.
    fn renders_inline(&self) -> bool {
        false
    }

    /// True for an invocation that only asks the venue to check it, so it
    /// moves nothing and the executor announces no real money.
    fn validates_only(&self) -> bool {
        false
    }

    /// Asked after the executor checks the leaf's key, so nobody confirms a
    /// call that cannot be sent. A question that needs what the leaf learns
    /// while running is the leaf's to ask.
    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(None)
    }
}

/// Delegate [`Execute`] from a command enum to the leaf impls of its variants.
///
/// Written rather than derived because the tree lives in [`kraken_contract`]:
/// a derive emits the enum-level impl at the enum's *definition* site, and that
/// impl names [`AppContext`] and [`CommandOutput`], which the contract crate
/// must never depend on.
///
/// Naming the variants here is not a second source of truth: one added in the
/// contract and omitted here fails to compile as a non-exhaustive match.
macro_rules! delegate_execute {
    ($enum:ty { $($variant:ident),+ $(,)? }) => {
        impl $crate::commands::Execute for $enum {
            async fn execute(
                self,
                ctx: &$crate::cli::AppContext,
            ) -> $crate::errors::Result<$crate::output::CommandOutput> {
                match self {
                    $(Self::$variant(cmd) => cmd.execute(ctx).await,)+
                }
            }

            fn renders_inline(&self) -> bool {
                match self {
                    $(Self::$variant(cmd) => cmd.renders_inline(),)+
                }
            }

            fn validates_only(&self) -> bool {
                match self {
                    $(Self::$variant(cmd) => cmd.validates_only(),)+
                }
            }

            fn confirmation(
                &self,
                ctx: &$crate::cli::AppContext,
            ) -> $crate::errors::Result<Option<$crate::commands::Confirmation>> {
                match self {
                    $(Self::$variant(cmd) => cmd.confirmation(ctx),)+
                }
            }
        }
    };
}

pub(crate) mod account;
mod attribution;
pub(crate) mod auth;
mod confirmation;
pub(crate) mod domain_bridge;
pub(crate) mod earn;
mod executor;
pub(crate) mod explain;
pub(crate) mod feedback;
pub(crate) mod funding;
pub(crate) mod futures;
pub(crate) mod futures_paper;
pub(crate) mod futures_ws;
pub(crate) mod journal_mirror;
pub(crate) mod lab;
pub(crate) mod market;
pub(crate) mod order;
pub(crate) mod paper;
pub(crate) mod playground;
pub(crate) mod plugin;
mod receipt;
pub(crate) mod recipe;
pub(crate) mod record;
pub(crate) mod replay;
pub(crate) mod session;
pub(crate) mod setup;
pub(crate) mod streamd;
mod streaming;
pub(crate) mod subaccount;
pub(crate) mod subscription;
pub(crate) mod tape;
mod whats_new;
pub(crate) mod workspace;
pub(crate) mod workspace_guard;
pub(crate) mod ws;

#[cfg(test)]
mod rest_contract;
#[cfg(test)]
pub(crate) mod test_support;

pub(crate) use self::confirmation::Confirmation;
pub use self::{
    executor::{dispatch, execute_command, run},
    workspace_guard::active_ledger,
};
pub(crate) use kraken_contract::command::Command;

#[cfg(test)]
mod tests {
    use super::{
        Command, Execute,
        test_support::{admitted_at, offline_ctx},
    };
    use crate::{cli::Cli, errors::ErrorCategory};
    use clap::Parser;
    use kraken_contract::tool::{CommandPath, Effect, Entry, Reach, Surface};
    use kraken_workspace::{Ledger, WorkspaceMode};
    use std::{io::IsTerminal as _, sync::Arc};

    /// A command family lives in exactly two halves that share a module name:
    /// its shapes in `kraken-contract`, its work here. A family is either fully
    /// moved or not started — never half, because a family with declarations on
    /// both sides is two sources of truth for one command.
    ///
    /// Walks the contract crate rather than a written list, so the invariant
    /// covers each family the moment it moves.
    #[test]
    fn a_command_family_declares_its_shapes_on_exactly_one_side() {
        let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let commands = engine.join("src/commands");
        let contract = engine.join("../kraken-contract/src");

        for entry in std::fs::read_dir(&contract).expect("the contract crate's src is readable") {
            let path = entry.expect("a readable dir entry").path();
            let Some(family) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // Not families. `value_types`/`domain_values` are values shared
            // across families rather than owned by one, `error` is how building
            // a request fails, `json_input` how a JSON argument decodes,
            // `command` is the root — whose executing half is this module — and
            // `tool` says how commands are published to an agent, which nothing
            // here executes.
            if matches!(
                family,
                "lib"
                    | "value_types"
                    | "domain_values"
                    | "error"
                    | "json_input"
                    | "command"
                    | "tool"
            ) {
                continue;
            }

            // A family is one file or a directory of them (`ws`).
            let work = [
                commands.join(format!("{family}.rs")),
                commands.join(family).join("mod.rs"),
            ]
            .into_iter()
            .find(|p| p.exists())
            .unwrap_or_else(|| {
                panic!("kraken_contract::{family} has no src/commands/{family} to execute it")
            });
            let work = std::fs::read_to_string(&work).expect("the executing half is readable");
            // The derive, not a mention of it: an import or a doc reference is
            // not a declaration.
            let declares_shapes = work.lines().any(|line| {
                line.trim_start().starts_with("#[derive(")
                    && (line.contains("Args") || line.contains("Subcommand"))
            });
            assert!(
                !declares_shapes,
                "src/commands/{family} still declares argument structs; a moved family keeps its \
                 shapes in kraken-contract alone"
            );
        }
    }

    /// The published examples, parsed through the real CLI parser: one
    /// `(classification, command)` pair per command the contract declares.
    ///
    /// This is the bridge the two halves of the tree otherwise lack. A leaf's
    /// [`Reach`] is a type-level const in `kraken-contract`;
    /// [`Execute::renders_inline`] is a method on a *value* here — so nothing
    /// could compare them without one command of every kind to hand.
    /// `EXAMPLE` is the only place the contract holds a whole invocation, and
    /// `every_command_offers_an_example` is what makes this total.
    fn examples() -> Vec<(&'static std::sync::Arc<Entry>, Command)> {
        let mut parsed = Vec::new();
        let mut rejected = Vec::new();
        for entry in Surface::shared().iter() {
            let Some(example) = entry.example else {
                continue;
            };
            match Cli::try_parse_from(words(example)) {
                Ok(Cli {
                    command: Some(command),
                    ..
                }) => parsed.push((entry, command)),
                Ok(_) => rejected.push(format!("{example} — parsed to no subcommand")),
                Err(e) => rejected.push(format!("{example} — {}", e.kind())),
            }
        }
        assert!(
            rejected.is_empty(),
            "a published example the CLI does not parse: {rejected:#?}"
        );
        parsed
    }

    /// Regression: `0_01` reached the paper engines and the workspace contract
    /// as 1. Each argv parses with `0.01`, so the refusal is the amount's.
    #[test]
    fn a_digit_separator_in_an_amount_is_refused_at_the_parse() {
        for argv in [
            "kraken paper buy BTCUSD {}",
            "kraken futures paper buy PF_XBTUSD {}",
            "kraken workspace create w1 --capital {} --mode paper",
        ] {
            let parse = |amount: &str| Cli::try_parse_from(argv.replace("{}", amount).split(' '));
            let err = parse("0_01").map(|_| ()).unwrap_err();
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::ValueValidation,
                "{argv}: {err}"
            );
            parse("0.01").unwrap_or_else(|e| panic!("{argv} with 0.01: {e}"));
        }
    }

    /// Splits a published example into argv the way a pasted line splits.
    ///
    /// Test-local on purpose: turning input into a [`Cli`] is a front-end's own
    /// job, so the REPL owns its copy (`kraken-shell`'s `shell_words`) and this
    /// crate must not grow a dependency on a front-end to reach it. Correctness
    /// in general is not required and not claimed — only correctness on the
    /// examples, which is self-policing: one this mis-splits fails to parse and
    /// [`examples`] names it.
    fn words(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut current = String::new();
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        for ch in line.chars() {
            match ch {
                _ if escaped => {
                    current.push(ch);
                    escaped = false;
                }
                '\\' if !single => escaped = true,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                ' ' | '\t' if !single && !double => {
                    if !current.is_empty() {
                        words.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            }
        }
        if !current.is_empty() {
            words.push(current);
        }
        words
    }

    /// Every example parses as the command it is filed under.
    ///
    /// This is what lets the two tests below trust their pairing: an example
    /// that drifted onto another leaf would compare one command's
    /// classification against another command's behaviour, and agree. Asked
    /// of the parsed command's own tag chain rather than of the text — a
    /// leading substring says only that the invocation starts the same way.
    #[test]
    fn every_published_example_parses_as_the_command_it_documents() {
        let wrong: Vec<&str> = examples()
            .iter()
            .filter(|(entry, command)| !is_command_at(command, entry.path()))
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        assert!(
            wrong.is_empty(),
            "an example that parses as some other command than its own: {wrong:#?}"
        );
    }

    /// Whether `command`'s wire form sits under `path`'s tag chain — the shape
    /// [`Command`] deserializes from, read back out.
    fn is_command_at(command: &Command, path: CommandPath) -> bool {
        let wire = serde_json::to_value(command).expect("the command tree serializes");
        let mut level = &wire;
        for tag in path.tags() {
            let Some(inner) = level.get(tag) else {
                return false;
            };
            level = inner;
        }
        true
    }

    /// Request logs count each tool by the leaf a parsed command classifies as,
    /// so a command classified as another skews the counts without failing
    /// anything.
    #[test]
    fn every_published_example_classifies_as_its_own_leaf() {
        let wrong: Vec<&str> = examples()
            .iter()
            .filter(|(entry, command)| {
                let leaf = command.classification();
                leaf.path != entry.path() || leaf.service != entry.group
            })
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        assert!(wrong.is_empty(), "classified as another leaf: {wrong:#?}");
    }

    /// A command the contract publishes as [`Reach::Stream`] must be one this
    /// engine answers for as inline. The contract's word is what an agent reads
    /// ("prints its own output as it runs"), so a leaf that no longer does has
    /// to lose the classification, not keep it.
    #[test]
    fn a_command_classified_as_streaming_renders_its_own_output() {
        let wrong: Vec<&str> = examples()
            .iter()
            .filter(|(entry, command)| entry.reach == Reach::Stream && !command.renders_inline())
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        assert!(
            wrong.is_empty(),
            "classified `Stream` but not inline — the contract says it streams and the engine \
             does not: {wrong:#?}"
        );
    }

    /// The mirror, and the direction that ships a broken tool: a command that
    /// writes its own stdout has no structured payload a tool call could carry,
    /// so `execute_command` refuses it. Advertising it anyway registers a tool
    /// that fails every call — silently, because discovery has no way to
    /// notice.
    #[test]
    fn an_inline_command_is_never_advertised_as_a_tool() {
        let wrong: Vec<&str> = examples()
            .iter()
            .filter(|(entry, command)| command.renders_inline() && entry.reach.is_tool())
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        assert!(
            wrong.is_empty(),
            "inline but classified callable — every tool call would be refused by \
             `execute_command`: {wrong:#?}"
        );
    }

    /// The published examples as they would really submit: a `--validate`
    /// dropped, so a dry-run example stands for the order it checks.
    fn submitting_examples() -> Vec<(&'static Arc<Entry>, Command)> {
        Surface::shared()
            .iter()
            .filter_map(|entry| {
                let example = entry.example?.replace(" --validate", "");
                let cli = Cli::try_parse_from(words(&example))
                    .unwrap_or_else(|e| panic!("{example} — {}", e.kind()));
                Some((entry, cli.command?))
            })
            .collect()
    }

    fn ledger_in(root: &std::path::Path, workspace: Option<(&str, WorkspaceMode)>) -> Ledger {
        let Some((name, mode)) = workspace else {
            return Ledger::resolve(root, None).unwrap();
        };
        let name: kraken_workspace::WorkspaceName = name.parse().unwrap();
        kraken_workspace::Workspaces::new(root)
            .create(
                kraken_workspace::CreateSpec {
                    name: name.clone(),
                    capital: rust_decimal::Decimal::ONE_THOUSAND,
                    currency: "USD".into(),
                    mode,
                    fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                    slippage_rate: rust_decimal::Decimal::ZERO,
                    allowed_pairs: None,
                },
                kraken_paper::spot::account::Origin::Cli,
            )
            .unwrap();
        Ledger::resolve(root, Some(&name)).unwrap()
    }

    /// The commands the executor announces real money for on `ledger`.
    fn announcing(ledger: &Ledger) -> Vec<&'static str> {
        let mut announced: Vec<&str> = submitting_examples()
            .iter()
            .filter(|(_, command)| super::executor::moves_real_money(command, ledger))
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        announced.sort_unstable();
        announced
    }

    /// Pinned: the real-account writers and the paper-safe verbs that reach the
    /// venue. A live workspace's guard refuses the writers before any banner.
    #[test]
    fn the_commands_that_announce_real_money_are_these() {
        let root = tempfile::tempdir().unwrap();
        let account = ledger_in(root.path(), None);
        let live = ledger_in(root.path(), Some(("prod", WorkspaceMode::Live)));
        let paper = ledger_in(root.path(), Some(("sim", WorkspaceMode::Paper)));

        assert_eq!(
            announcing(&account),
            [
                "kraken deposit addresses",
                "kraken earn allocate",
                "kraken earn deallocate",
                "kraken export-delete",
                "kraken export-report",
                "kraken export-retrieve",
                "kraken futures batch-order",
                "kraken futures cancel",
                "kraken futures cancel-after",
                "kraken futures cancel-all",
                "kraken futures edit-order",
                "kraken futures order buy",
                "kraken futures order sell",
                "kraken futures set-leverage",
                "kraken futures set-pnl-preference",
                "kraken futures set-subaccount-status",
                "kraken futures transfer",
                "kraken futures wallet-transfer",
                "kraken order amend",
                "kraken order batch",
                "kraken order buy",
                "kraken order cancel",
                "kraken order cancel-after",
                "kraken order cancel-all",
                "kraken order cancel-batch",
                "kraken order edit",
                "kraken order sell",
                "kraken subaccount create",
                "kraken subaccount transfer",
                "kraken wallet-transfer",
                "kraken withdraw",
                "kraken withdrawal cancel",
                "kraken ws add-order",
                "kraken ws amend-order",
                "kraken ws batch-add",
                "kraken ws batch-cancel",
                "kraken ws cancel-after",
                "kraken ws cancel-all",
                "kraken ws cancel-order",
            ]
        );
        assert_eq!(announcing(&live), announcing(&account));
        assert!(announcing(&paper).is_empty(), "{:?}", announcing(&paper));
    }

    /// A dry run asks the venue to check an order and places nothing.
    #[test]
    fn a_validate_only_order_announces_nothing() {
        let root = tempfile::tempdir().unwrap();
        let account = ledger_in(root.path(), None);
        for argv in [
            "kraken order buy BTC/USD 0.001 --type limit --price 50000 --validate",
            "kraken order sell BTC/USD 0.001 --type limit --price 50000 --validate",
            "kraken order batch orders.json --pair BTC/USD --validate",
            "kraken ws add-order --order-type limit --side buy --symbol BTC/USD --order-qty 0.001 \
             --limit-price 50000 --validate",
            "kraken ws batch-add --symbol BTC/USD --orders [] --validate",
        ] {
            let command = Cli::try_parse_from(words(argv))
                .unwrap_or_else(|e| panic!("{argv}: {e}"))
                .command
                .unwrap_or_else(|| panic!("{argv} names no command"));
            assert!(
                !super::executor::moves_real_money(&command, &account),
                "{argv}"
            );
        }
    }

    /// The examples that declare a question, asked on the real account: the
    /// one a line with no workspace addresses.
    fn asking_first() -> Vec<(&'static Arc<Entry>, Command)> {
        let ctx = admitted_at(&offline_ctx(None, None), &std::env::temp_dir(), None);
        examples()
            .into_iter()
            .filter(|(_, command)| {
                command
                    .confirmation(&ctx)
                    .expect("a line with no workspace reads no manifest")
                    .is_some()
            })
            .collect()
    }

    /// Pinned: a prompt changes what a user must answer. Leaves that ask only
    /// once they know what (`workspace promote`, a live `order cancel-all`) are
    /// not listed.
    #[test]
    fn the_commands_that_ask_before_they_run_are_these() {
        let mut asking: Vec<&str> = asking_first()
            .iter()
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        asking.sort_unstable();
        assert_eq!(
            asking,
            [
                "kraken auth reset",
                "kraken earn allocate",
                "kraken earn deallocate",
                "kraken futures cancel-all",
                "kraken futures transfer",
                "kraken futures wallet-transfer",
                "kraken order cancel-all",
                "kraken subaccount transfer",
                "kraken wallet-transfer",
                "kraken withdraw",
            ]
        );
    }

    /// Regression: the published example sent `Spot`/`Futures`, which Kraken
    /// refuses (`EGeneral:Invalid arguments`); it takes the wallets' full
    /// names.
    #[tokio::test]
    async fn the_wallet_transfer_example_names_the_wallets_as_kraken_does() {
        use super::test_support::{mount_private, venue_ctx};

        let server = wiremock::MockServer::start().await;
        mount_private(&server, "WalletTransfer").await;
        let (_, command) = examples()
            .into_iter()
            .find(|(entry, _)| entry.name.to_string() == "kraken_wallet_transfer")
            .expect("wallet-transfer publishes an example");

        super::dispatch(&venue_ctx(server.uri(), "key"), command)
            .await
            .expect("the example transfers");

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["from"], "Spot Wallet");
        assert_eq!(body["to"], "Futures Wallet");
    }

    /// A prompt guards a change: a read, or a local write, never asks first.
    #[test]
    fn only_a_command_that_changes_the_account_asks_first() {
        let wrong: Vec<&str> = asking_first()
            .iter()
            .filter(|(entry, _)| {
                !(entry.effect.is_dangerous() || entry.effect == Effect::LocalOrLive)
            })
            .map(|(entry, _)| entry.command.as_str())
            .collect();
        assert!(
            wrong.is_empty(),
            "asks before a call the contract says changes nothing: {wrong:#?}"
        );
    }

    /// Nobody is asked to confirm a call that cannot be sent: with no key, a
    /// command that signs fails `auth` before its question.
    #[tokio::test]
    async fn a_keyless_line_fails_auth_before_it_is_asked() {
        // A terminal would show the prompt this test must never reach.
        if std::io::stdin().is_terminal() {
            return;
        }
        let ctx = offline_ctx(None, None);
        for (entry, command) in asking_first() {
            if !entry.credentials.always_signs() {
                continue;
            }
            let Err(err) = super::dispatch(&ctx, command).await else {
                panic!("{}: ran with no key", entry.command);
            };
            assert_eq!(
                err.category(),
                ErrorCategory::Auth,
                "{}: {err}",
                entry.command
            );
        }
    }
}

delegate_execute!(Command {
    Market,
    Account,
    Auth,
    Tape,
    Deposit,
    Earn,
    Explain,
    Feedback,
    Futures,
    Lab,
    Order,
    Paper,
    Plugin,
    Recipe,
    Subaccount,
    WalletTransfer,
    Withdraw,
    Withdrawal,
    Workspace,
    Streaming,
    Session,
    Playground,
    WhatsNew
});
