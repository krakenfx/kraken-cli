//! The ledger a command's journal records: a paper workspace's, the whole real
//! account's, or a live workspace's slice. Resolved once per command from a
//! caller-supplied config root, so every reader agrees on its mode and paths.

use crate::{
    JOURNAL_FILE, Result, WorkspaceError, WorkspaceManifest, WorkspaceMode, WorkspaceName,
    Workspaces, session::predates_live, workspace_dir,
};
use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub enum Ledger {
    /// A paper workspace: fills come from folding market data.
    Simulated(WorkspaceLedger),
    /// The whole real account, journalled at the config root.
    Account(AccountLedger),
    /// A live workspace's slice of the real account.
    Allocation(WorkspaceLedger),
}

/// The real account's ledger: its journal, sessions and decision log sit at
/// the config root.
#[derive(Debug, Clone)]
pub struct AccountLedger {
    root: PathBuf,
}

/// A named workspace's ledger, with the contract that proved its mode.
#[derive(Debug, Clone)]
pub struct WorkspaceLedger {
    root: PathBuf,
    scope: PathBuf,
    name: WorkspaceName,
    manifest: WorkspaceManifest,
}

/// How a command brings a ledger's journal up to date before trusting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    /// The simulator's journal is its own truth.
    AsRecorded,
    /// The real account's mirror: a fresh journal is anchored with the venue's
    /// balances.
    Attach,
    /// A live workspace's slice: the venue's verdict on its own orders is
    /// folded in first.
    Sync,
}

/// How a real-money ledger learns what the venue did that its mirror missed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heal {
    /// The whole account owns every venue trade, so it heals wholesale from
    /// trade history.
    TradeHistory,
    /// A live workspace owns only the orders it recorded, so it folds each
    /// one's verdict by transaction ID: trade history would credit it another
    /// strategy's fills.
    TxidFold,
}

/// What would settle fills from recorded prices onto a ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayAct {
    /// `session start --from`.
    Start,
    /// Sealing a lab plan that commits the scope to a replay leg.
    SealLeg,
    /// Closing a replay session's window.
    Close,
    /// Reading a replay session's still-open window.
    ReadOpenWindow,
}

impl Ledger {
    /// The ledger `workspace` names under `root`, reading its contract once;
    /// no workspace, or `default`, is the real account.
    pub fn resolve(root: impl Into<PathBuf>, workspace: Option<&WorkspaceName>) -> Result<Self> {
        let root = root.into();
        match workspace.filter(|name| !name.is_default()) {
            None => Ok(Self::Account(AccountLedger { root })),
            Some(name) => Ok(WorkspaceLedger::open(root, name)?.into()),
        }
    }

    /// The config root: the workspaces and the shared tape library live under
    /// it.
    pub fn root(&self) -> &Path {
        match self {
            Self::Account(account) => &account.root,
            Self::Simulated(workspace) | Self::Allocation(workspace) => workspace.root(),
        }
    }

    /// The directory holding this ledger's journal, sessions and decision log.
    pub fn scope(&self) -> &Path {
        match self {
            Self::Account(account) => &account.root,
            Self::Simulated(workspace) | Self::Allocation(workspace) => workspace.scope(),
        }
    }

    pub fn journal(&self) -> PathBuf {
        self.scope().join(JOURNAL_FILE)
    }

    /// The named workspace behind this ledger; `None` for the real account.
    pub fn workspace(&self) -> Option<&WorkspaceLedger> {
        match self {
            Self::Account(_) => None,
            Self::Simulated(workspace) | Self::Allocation(workspace) => Some(workspace),
        }
    }

    /// True for a live workspace too: its slice trades on the real account.
    pub fn is_real_account(&self) -> bool {
        match self {
            Self::Simulated(_) => false,
            Self::Account(_) | Self::Allocation(_) => true,
        }
    }

    pub fn opening(&self) -> Opening {
        match self {
            Self::Simulated(_) => Opening::AsRecorded,
            Self::Account(_) => Opening::Attach,
            Self::Allocation(_) => Opening::Sync,
        }
    }

    /// `None` for the simulator, whose journal holds every fill it made.
    pub fn heal(&self) -> Option<Heal> {
        match self {
            Self::Simulated(_) => None,
            Self::Account(_) => Some(Heal::TradeHistory),
            Self::Allocation(_) => Some(Heal::TxidFold),
        }
    }

    /// Refuse `act` unless fills a tape settles may land here: only the
    /// simulator's journal takes them, since a journal of real venue
    /// executions cannot be reproduced from a tape.
    pub fn ensure_replay_settles(&self, act: ReplayAct) -> Result<()> {
        let workspace = match self {
            Self::Simulated(_) => return Ok(()),
            Self::Account(_) => return refuse_on_account(act),
            Self::Allocation(workspace) => workspace,
        };
        let not_reproducible = |what: &str| WorkspaceError::NotReproducibleOnLiveLedger {
            what: what.to_string(),
            workspace: workspace.name().to_string(),
        };
        Err(match act {
            ReplayAct::Start => not_reproducible("session start --from"),
            ReplayAct::SealLeg => not_reproducible("a sealed replay leg"),
            ReplayAct::Close => WorkspaceError::ReplayNotClosable,
            ReplayAct::ReadOpenWindow => WorkspaceError::ReplayNotReadable,
        })
    }
}

fn refuse_on_account(act: ReplayAct) -> Result<()> {
    Err(match act {
        // The real account refuses the leg when it starts, not at the seal.
        ReplayAct::SealLeg => return Ok(()),
        ReplayAct::Start => WorkspaceError::ReplayOnAccount,
        ReplayAct::Close => WorkspaceError::ReplayNotClosable,
        ReplayAct::ReadOpenWindow => WorkspaceError::ReplayNotReadable,
    })
}

impl From<WorkspaceLedger> for Ledger {
    fn from(workspace: WorkspaceLedger) -> Self {
        match workspace.mode() {
            WorkspaceMode::Paper => Self::Simulated(workspace),
            WorkspaceMode::Live => Self::Allocation(workspace),
        }
    }
}

impl WorkspaceLedger {
    /// `name`'s ledger under `root`, its contract read once.
    pub fn open(root: impl Into<PathBuf>, name: &WorkspaceName) -> Result<Self> {
        let root = root.into();
        let manifest = Workspaces::new(&root).manifest(name)?;
        Self::new(root, manifest)
    }

    /// The ledger of a contract the caller just read or wrote, under `root`.
    pub fn new(root: impl Into<PathBuf>, manifest: WorkspaceManifest) -> Result<Self> {
        let root = root.into();
        let name: WorkspaceName = manifest.name.parse()?;
        Ok(Self {
            scope: workspace_dir(&root, &name),
            root,
            name,
            manifest,
        })
    }

    pub fn mode(&self) -> WorkspaceMode {
        self.manifest.mode
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn scope(&self) -> &Path {
        &self.scope
    }

    pub fn journal(&self) -> PathBuf {
        self.scope.join(JOURNAL_FILE)
    }

    pub fn name(&self) -> &WorkspaceName {
        &self.name
    }

    pub fn manifest(&self) -> &WorkspaceManifest {
        &self.manifest
    }

    /// When this workspace's fills stopped being simulated, as its journal
    /// records it. Takes no lock: it only discloses which money past sessions
    /// used, and must not fail beside a session recording now.
    pub fn live_since(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(kraken_paper::spot::account::live_since_at(self.journal())?)
    }

    /// Whose money the fills of a session window anchored at `window_anchor`
    /// (its end, or its start when never sealed) were.
    pub fn money_source(&self, window_anchor: Option<DateTime<Utc>>) -> Result<MoneySource> {
        Ok(match self.mode() {
            WorkspaceMode::Paper => MoneySource::Simulated,
            WorkspaceMode::Live if predates_live(window_anchor, self.live_since()?) => {
                MoneySource::PaperEra
            }
            WorkspaceMode::Live => MoneySource::Venue,
        })
    }
}

/// Whose money a workspace session's fills were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneySource {
    /// A paper workspace's simulator.
    Simulated,
    /// A live workspace's real executions, against its allocation.
    Venue,
    /// A live workspace's window that closed by its promotion: simulated.
    PaperEra,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreateSpec;
    use kraken_paper::spot::account::{Origin, PaperAccount};
    use rust_decimal_macros::dec;

    fn create(root: &Path, name: &str, mode: WorkspaceMode) -> WorkspaceName {
        let name: WorkspaceName = name.parse().unwrap();
        Workspaces::new(root)
            .create(
                CreateSpec {
                    name: name.clone(),
                    capital: dec!(1_000),
                    currency: "USD".into(),
                    mode,
                    fees: kraken_paper::spot::FeeRates::DEFAULT,
                    slippage_rate: dec!(0),
                    allowed_pairs: None,
                },
                Origin::Cli,
            )
            .unwrap();
        name
    }

    #[test]
    fn no_workspace_and_default_are_the_real_account_at_the_root() {
        let root = tempfile::tempdir().unwrap();
        let default: WorkspaceName = crate::DEFAULT_WORKSPACE.parse().unwrap();
        for workspace in [None, Some(&default)] {
            let ledger = Ledger::resolve(root.path(), workspace).unwrap();
            assert!(matches!(ledger, Ledger::Account(_)));
            assert_eq!(ledger.journal(), root.path().join(JOURNAL_FILE));
        }
    }

    #[test]
    fn a_workspace_ledger_follows_its_contracts_mode_under_its_own_scope() {
        let root = tempfile::tempdir().unwrap();
        let paper = create(root.path(), "sim", WorkspaceMode::Paper);
        let live = create(root.path(), "prod", WorkspaceMode::Live);

        let simulated = Ledger::resolve(root.path(), Some(&paper)).unwrap();
        let allocation = Ledger::resolve(root.path(), Some(&live)).unwrap();

        assert!(matches!(simulated, Ledger::Simulated(_)));
        assert!(matches!(allocation, Ledger::Allocation(_)));
        assert_eq!(
            allocation.journal(),
            workspace_dir(root.path(), &live).join(JOURNAL_FILE)
        );
    }

    #[test]
    fn a_missing_workspace_does_not_resolve() {
        let root = tempfile::tempdir().unwrap();
        let ghost: WorkspaceName = "ghost".parse().unwrap();
        let err = Ledger::resolve(root.path(), Some(&ghost)).unwrap_err();
        assert!(matches!(err, WorkspaceError::NotFound(_)), "{err}");
    }

    #[test]
    fn only_a_simulated_ledger_settles_a_replay() {
        let root = tempfile::tempdir().unwrap();
        let paper = create(root.path(), "sim", WorkspaceMode::Paper);
        let live = create(root.path(), "prod", WorkspaceMode::Live);
        let simulated = Ledger::resolve(root.path(), Some(&paper)).unwrap();
        let account = Ledger::resolve(root.path(), None).unwrap();
        let allocation = Ledger::resolve(root.path(), Some(&live)).unwrap();
        let acts = [
            ReplayAct::Start,
            ReplayAct::SealLeg,
            ReplayAct::Close,
            ReplayAct::ReadOpenWindow,
        ];

        for act in acts {
            assert!(simulated.ensure_replay_settles(act).is_ok(), "{act:?}");
            assert!(allocation.ensure_replay_settles(act).is_err(), "{act:?}");
        }
        for act in [
            ReplayAct::Start,
            ReplayAct::Close,
            ReplayAct::ReadOpenWindow,
        ] {
            assert!(account.ensure_replay_settles(act).is_err(), "{act:?}");
        }
    }

    /// Sealing at the account root commits to nothing it can run, and the
    /// leg's own start is where the account refuses.
    #[test]
    fn the_real_account_refuses_a_replay_leg_at_its_start_not_its_seal() {
        let root = tempfile::tempdir().unwrap();
        let account = Ledger::resolve(root.path(), None).unwrap();
        assert!(account.ensure_replay_settles(ReplayAct::SealLeg).is_ok());
        assert!(matches!(
            account.ensure_replay_settles(ReplayAct::Start),
            Err(WorkspaceError::ReplayOnAccount)
        ));
    }

    #[test]
    fn a_live_workspace_names_itself_and_the_act_it_refuses() {
        let root = tempfile::tempdir().unwrap();
        let live = create(root.path(), "prod", WorkspaceMode::Live);
        let allocation = Ledger::resolve(root.path(), Some(&live)).unwrap();
        let err = allocation
            .ensure_replay_settles(ReplayAct::SealLeg)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "'a sealed replay leg' settles fills from recorded prices and workspace 'prod' is \
             live: a journal of real venue executions cannot be reproduced from a tape. Run it in \
             a paper workspace, then promote."
        );
    }

    /// Regression: reading the promotion date took the journal's writer lock,
    /// so it failed "in use" while an order or a session wrote the journal.
    #[test]
    fn live_since_reads_while_another_handle_holds_the_journal() {
        let root = tempfile::tempdir().unwrap();
        let name = create(root.path(), "prod", WorkspaceMode::Paper);
        let workspace = WorkspaceLedger::open(root.path(), &name).unwrap();
        let mut writer = PaperAccount::open_at(workspace.journal(), Origin::Cli).unwrap();
        writer
            .promote(
                kraken_paper::spot::PaperConfig {
                    balance: dec!(1_000),
                    currency: "USD".into(),
                    fees: kraken_paper::spot::FeeRates::DEFAULT,
                    slippage_rate: kraken_paper::spot::DEFAULT_SLIPPAGE_RATE,
                },
                "workspace promote",
            )
            .unwrap();

        let live_since = workspace.live_since().expect("no lock taken");

        assert!(live_since.is_some());
        drop(writer);
    }

    fn promote_journal(workspace: &WorkspaceLedger) -> DateTime<Utc> {
        let mut journal = PaperAccount::open_at(workspace.journal(), Origin::Cli).unwrap();
        journal
            .promote(
                kraken_paper::spot::PaperConfig {
                    balance: dec!(1_000),
                    currency: "USD".into(),
                    fees: kraken_paper::spot::FeeRates::DEFAULT,
                    slippage_rate: kraken_paper::spot::DEFAULT_SLIPPAGE_RATE,
                },
                "workspace promote",
            )
            .unwrap();
        journal.live_since().expect("promoted")
    }

    /// A window that closed by the promotion earned simulated money; one
    /// closing after it, real money.
    #[test]
    fn a_live_workspaces_window_is_paper_era_up_to_its_promotion() {
        let root = tempfile::tempdir().unwrap();
        let name = create(root.path(), "prod", WorkspaceMode::Live);
        let workspace = WorkspaceLedger::open(root.path(), &name).unwrap();
        let promoted = promote_journal(&workspace);
        let after = promoted + chrono::Duration::seconds(1);

        assert_eq!(
            workspace.money_source(Some(promoted)).unwrap(),
            MoneySource::PaperEra
        );
        assert_eq!(
            workspace.money_source(Some(after)).unwrap(),
            MoneySource::Venue
        );
    }

    #[test]
    fn a_live_workspace_created_live_has_no_paper_era() {
        let root = tempfile::tempdir().unwrap();
        let name = create(root.path(), "prod", WorkspaceMode::Live);
        let workspace = WorkspaceLedger::open(root.path(), &name).unwrap();

        assert_eq!(
            workspace.money_source(Some(Utc::now())).unwrap(),
            MoneySource::Venue
        );
    }
}
