//! Which ledger a command runs on, and what the active workspace cannot
//! honestly do — resolved once per command for the CLI, REPL and MCP alike.

use crate::{
    cli::AppContext,
    config,
    errors::{ErrorCategory, KrakenError, Result},
    logging::REAL_MONEY_TARGET,
    url_policy::AccountEndpoint,
};
use kraken_contract::{
    command::Command, lab::LabCommand, paper::PaperCommand, session::SessionCommand,
    tool::CommandPath,
};
use kraken_workspace::{
    Ledger, WorkspaceError, WorkspaceName,
    ledger::{ReplayAct, WorkspaceLedger},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// The config root and the ledger one command was admitted to. A failed read
/// is kept, so every reader of the one resolution reports the same failure.
#[derive(Clone, Debug)]
pub(crate) struct LedgerScope {
    root: std::result::Result<PathBuf, Unresolved>,
    ledger: std::result::Result<Arc<Ledger>, Unresolved>,
}

/// Why a scope did not resolve, held as the error it raises.
#[derive(Clone, Debug)]
enum Unresolved {
    NoConfigDir,
    Workspace {
        category: ErrorCategory,
        message: String,
    },
}

impl From<WorkspaceError> for Unresolved {
    fn from(err: WorkspaceError) -> Self {
        Self::Workspace {
            category: err.category(),
            message: err.to_string(),
        }
    }
}

impl From<&Unresolved> for KrakenError {
    fn from(unresolved: &Unresolved) -> Self {
        match unresolved {
            Unresolved::NoConfigDir => config::no_config_dir(),
            Unresolved::Workspace { category, message } => {
                Self::categorized(*category, message.clone())
            }
        }
    }
}

impl LedgerScope {
    /// Read fresh on every call: the long-lived MCP server and shell must see
    /// edits and deletions.
    pub(crate) fn of(ctx: &AppContext) -> Self {
        Self::resolve(config::config_root(), ctx.workspace.as_deref())
    }

    /// The scope `workspace` names under `root`, its contract read once.
    pub(crate) fn resolve(root: Option<PathBuf>, workspace: Option<&str>) -> Self {
        let root = root.ok_or(Unresolved::NoConfigDir);
        let ledger = root.clone().and_then(|root| {
            let name = workspace
                .map(str::parse::<WorkspaceName>)
                .transpose()
                .map_err(Unresolved::from)?;
            Ledger::resolve(root, name.as_ref())
                .map(Arc::new)
                .map_err(Unresolved::from)
        });
        Self { root, ledger }
    }

    pub(crate) fn root(&self) -> Result<&Path> {
        self.root.as_deref().map_err(KrakenError::from)
    }

    pub(crate) fn ledger(&self) -> Result<&Ledger> {
        self.ledger.as_deref().map_err(KrakenError::from)
    }

    /// The ledger when its workspace could be read. A reader that can go on
    /// without it leaves the failure to the one that needs the ledger.
    pub(crate) fn readable(&self) -> Option<&Ledger> {
        self.ledger.as_deref().ok()
    }
}

/// The ledger `ctx`'s workspace names, read now — for a front-end announcing
/// which account it addresses.
pub fn active_ledger(ctx: &AppContext) -> Result<Ledger> {
    LedgerScope::of(ctx).ledger().cloned()
}

/// Say on stderr that what runs on `ledger` reaches the account at `account`.
pub(crate) fn announce_real_money(ledger: &Ledger, account: &AccountEndpoint) {
    match ledger {
        Ledger::Simulated(_) => {}
        Ledger::Account(_) => warn_live_account(account),
        Ledger::Allocation(workspace) => warn_live_workspace(workspace, account),
    }
}

/// The workspaces guide quotes it for Kraken's own host.
fn live_notice(account: &AccountEndpoint) -> String {
    format!("live: this goes to {account}")
}

pub(crate) fn warn_live_account(account: &AccountEndpoint) {
    tracing::warn!(
        target: REAL_MONEY_TARGET,
        custom_host = account.custom_host().map(tracing::field::display),
        "{}",
        live_notice(account)
    );
}

/// Leads with the same notice as [`warn_live_account`], so one message
/// identifies the account in both warnings.
pub(crate) fn warn_live_workspace(workspace: &WorkspaceLedger, account: &AccountEndpoint) {
    let name = workspace.name();
    tracing::warn!(
        target: REAL_MONEY_TARGET,
        custom_host = account.custom_host().map(tracing::field::display),
        workspace = %name,
        "{}. workspace '{name}' is an allocation ledger over that account, not a separate balance",
        live_notice(account)
    );
}

/// Classifies the command before reading the ledger, so unaffected commands
/// never need it and lifecycle verbs (which name their workspace) are never
/// blocked by a stale ambient one.
pub(crate) fn enforce(scope: &LedgerScope, command: &Command) -> Result<()> {
    match classify(command) {
        Some(refusal) => refusal.judge(scope.ledger()?),
        None => Ok(()),
    }
}

enum Refusal {
    /// A workspace scopes its commands away from the real account, whichever
    /// mode it is in: its paper or allocation ledger cannot record this.
    RealAccountWrite(CommandPath),
    FuturesPaperMutation,
    /// A simulator verb aimed at a workspace whose ledger records real fills.
    /// Refused only in live mode — the same verb is the point in paper mode.
    SimulatedOnLiveLedger {
        what: CommandPath,
        live_verb: CommandPath,
    },
    /// A verb that settles fills from recorded prices.
    Replay(ReplayAct),
}

impl Refusal {
    fn judge(self, ledger: &Ledger) -> Result<()> {
        let refused = match (self, ledger) {
            (Self::RealAccountWrite(_) | Self::FuturesPaperMutation, Ledger::Account(_))
            | (Self::SimulatedOnLiveLedger { .. }, Ledger::Account(_) | Ledger::Simulated(_)) => {
                return Ok(());
            }
            (
                Self::RealAccountWrite(command),
                Ledger::Simulated(workspace) | Ledger::Allocation(workspace),
            ) => workspace.manifest().unsupported(command.to_string()),
            (
                Self::FuturesPaperMutation,
                Ledger::Simulated(workspace) | Ledger::Allocation(workspace),
            ) => WorkspaceError::FuturesUnscoped {
                workspace: workspace.name().to_string(),
            },
            (Self::SimulatedOnLiveLedger { what, live_verb }, Ledger::Allocation(workspace)) => {
                WorkspaceError::SimulationOnLiveLedger {
                    what: what.to_string(),
                    workspace: workspace.name().to_string(),
                    live_verb: live_verb.to_string(),
                }
            }
            (Self::Replay(act), ledger) => return Ok(ledger.ensure_replay_settles(act)?),
        };
        Err(refused.into())
    }
}

fn classify(command: &Command) -> Option<Refusal> {
    let leaf = command.classification();
    if leaf.writes_the_real_account() {
        return Some(Refusal::RealAccountWrite(leaf.path));
    }
    if leaf.writes_futures_paper() {
        return Some(Refusal::FuturesPaperMutation);
    }
    simulated_verb(command, leaf.path).or_else(|| replay_verb(command))
}

/// Replaying a tape, or sealing a plan to replay one, settles fills from
/// recorded prices. Scoring reads fills verbatim, so `workspace promote` still
/// grades its evidence in the workspace it promoted.
fn replay_verb(command: &Command) -> Option<Refusal> {
    let act = match command {
        Command::Session(SessionCommand::Start(args)) if args.is_replay() => ReplayAct::Start,
        // Not `lab new` as such: a live-only plan runs here fine. Only the
        // replay leg is unrunnable, and sealing is irreversible, so refuse at
        // the seal rather than stranding the plan at `lab next`.
        Command::Lab(LabCommand::New(args)) if args.plans_a_replay_leg() => ReplayAct::SealLeg,
        _ => return None,
    };
    Some(Refusal::Replay(act))
}

/// The spot simulator's own verbs. Every one of them writes to the journal it
/// is pointed at — the reads too, because they reconcile resting orders into
/// simulated fills first — so against a live workspace they would forge fills
/// into a ledger that is supposed to hold only what the venue did.
/// `paper init/reset/status/balance` are excluded: they are aliases of the
/// `workspace` verbs and carry that family's own mode handling.
fn simulated_verb(command: &Command, what: CommandPath) -> Option<Refusal> {
    let Command::Paper(PaperCommand::Trade(cmd)) = command else {
        return None;
    };
    Some(Refusal::SimulatedOnLiveLedger {
        what,
        live_verb: cmd.live_twin(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Agents match the banner the workspaces guide shows them.
    #[test]
    fn the_workspaces_guide_quotes_the_live_banner() {
        let guide = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../guides/workspaces.md"
        ));
        assert!(guide.contains(&live_notice(&AccountEndpoint::Kraken)));
    }

    /// One resolution, one failure: every reader of an unreadable workspace
    /// reports the same error the read raised.
    #[test]
    fn an_unreadable_workspace_fails_every_reader_alike() {
        let root = tempfile::tempdir().unwrap();
        let scope = LedgerScope::resolve(Some(root.path().to_path_buf()), Some("ghost"));

        let first = scope.ledger().unwrap_err();
        let second = scope.ledger().unwrap_err();

        assert_eq!(first.to_string(), second.to_string());
        assert_eq!(first.category(), ErrorCategory::Validation);
        assert!(first.to_string().contains("Workspace 'ghost' not found"));
        assert!(scope.readable().is_none());
        assert_eq!(scope.root().unwrap(), root.path());
    }

    /// The refusal names each simulator verb and the real-account verb that
    /// replaces it, as published.
    #[test]
    fn each_simulator_verb_names_its_live_twin() {
        let cases: [(&[&str], &str, &str); 6] = [
            (&["paper", "buy", "BTCUSD", "1"], "paper buy", "order buy"),
            (
                &["paper", "sell", "BTCUSD", "1"],
                "paper sell",
                "order sell",
            ),
            (&["paper", "orders"], "paper orders", "open-orders"),
            (&["paper", "cancel", "P-1"], "paper cancel", "order cancel"),
            (
                &["paper", "cancel-all"],
                "paper cancel-all",
                "order cancel-all",
            ),
            (&["paper", "history"], "paper history", "trades-history"),
        ];
        for (argv, what, live) in cases {
            let Some(Refusal::SimulatedOnLiveLedger {
                what: got,
                live_verb,
            }) = classify(&crate::commands::test_support::parse(argv))
            else {
                panic!("{argv:?} is not refused on a live ledger");
            };
            assert_eq!(
                (got.to_string(), live_verb.to_string()),
                (what.into(), live.into())
            );
        }
    }
}
