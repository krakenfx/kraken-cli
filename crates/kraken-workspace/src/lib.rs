//! Isolated account scopes for paper and live trading.
//!
//! Journals, sessions, and experiments are workspace-local; recorded market
//! data remains global.

pub mod allocation;
mod app;
pub mod backing;
pub mod ledger;
mod manifest;
mod naming;
pub mod policy;
pub mod promote;
pub mod receipt;
pub mod report;
pub mod session;
mod store;

pub use app::{
    AssetBalance, CreateSpec, FeeRateOverrides, ListedWorkspace, ResetOverrides, Target,
    WorkspaceBalances, WorkspaceOverview, Workspaces, journal_balances,
};
pub use ledger::Ledger;
pub use manifest::{
    DECISIONS_FILE, JOURNAL_FILE, WORKSPACE_FILE, WORKSPACE_VERSION, WorkspaceManifest,
    WorkspaceMode, is_compatible,
};
pub use naming::{DEFAULT_WORKSPACE, WorkspaceName};
use std::path::{Path, PathBuf};
pub use store::{journal_path, manifest_path};

pub type Result<T, E = WorkspaceError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    /// The name has no home under `workspaces/` — scoping into it would
    /// silently create a parallel empty tree. → envelope `validation`.
    #[error(
        "Workspace '{0}' not found. Create it with 'kraken workspace create {0} --capital \
         <amount> --mode paper --fee-rate <rate>'."
    )]
    NotFound(String),
    /// A create under a name that already holds an account. → envelope
    /// `validation`.
    #[error("Workspace '{0}' already exists.")]
    Exists(String),
    /// Bad name or spec input. → envelope `validation`.
    #[error("{0}")]
    Spec(String),
    #[error(
        "a new paper account requires --fee-rate, both --maker-fee-rate and --taker-fee-rate, or \
         --fee-rates-from <PAIR>"
    )]
    MissingPaperFees,
    /// A balance-setting operation on an account whose capital is not locally
    /// managed (the real account, or a non-paper mode). → envelope
    /// `validation`.
    #[error("{0}")]
    CapitalManaged(String),
    /// Refuses pairs outside the workspace allow-list.
    #[error("pair {pair} is not permitted in workspace '{workspace}' (allowed: {allowed})")]
    PairNotAllowed {
        pair: String,
        workspace: String,
        allowed: String,
    },
    /// A relative price, which the venue resolves against a last trade the
    /// ledger cannot see, so no funds check can cost it. → envelope
    /// `validation`.
    #[error(
        "Price '{price}' is relative to the last trade, so a {mode} workspace cannot check its \
         cost; give an absolute price"
    )]
    RelativePrice { price: String, mode: WorkspaceMode },
    /// A money surface with no paper equivalent, refused inside a paper
    /// workspace rather than silently degraded. → envelope `validation`.
    #[error(
        "{what} has no paper equivalent; workspace '{workspace}' is mode paper. Promote the \
         workspace (kraken workspace promote) or unset KRAKEN_WORKSPACE to use the real account."
    )]
    NoPaperEquivalent { what: String, workspace: String },
    /// A command a live workspace cannot attribute to its allocation. Promotion
    /// is paper's way out, so it is not offered. → envelope `validation`.
    #[error(
        "{what} is not available in a live workspace (workspace '{workspace}'). Unset \
         KRAKEN_WORKSPACE to use it on the real account."
    )]
    NotInLiveWorkspace { what: String, workspace: String },
    /// Futures paper state is still global (one snapshot for every scope) —
    /// mutating it from inside a workspace would corrupt shared state.
    /// → envelope `validation`.
    #[error("futures paper is not workspace-scoped yet; run it without a workspace")]
    FuturesUnscoped { workspace: String },
    /// The simulator would forge fills into a ledger that records real ones.
    /// → envelope `validation`.
    // `live_verb` is sometimes a read (`open-orders`), so the closing clause
    // cannot say "to trade".
    #[error(
        "'{what}' simulates fills and workspace '{workspace}' is live: its ledger records only \
         real venue activity. Use '{live_verb}' instead, or a paper workspace to simulate."
    )]
    SimulationOnLiveLedger {
        what: String,
        workspace: String,
        live_verb: String,
    },
    /// Replaying a tape, or sealing a plan that commits to replaying one:
    /// both settle fills from recorded prices, which a journal of real
    /// executions cannot reproduce. Scoring is not refused — it reads fills
    /// from the journal. → envelope `validation`.
    #[error(
        "'{what}' settles fills from recorded prices and workspace '{workspace}' is live: a \
         journal of real venue executions cannot be reproduced from a tape. Run it in a paper \
         workspace, then promote."
    )]
    NotReproducibleOnLiveLedger { what: String, workspace: String },
    /// A replay started on the real account, whose journal mirrors real venue
    /// orders. → envelope `validation`.
    #[error(
        "session start --from settles fills from recorded prices, which cannot be folded into the \
         real account's journal — run the replay inside a paper workspace (--workspace or \
         KRAKEN_WORKSPACE)"
    )]
    ReplayOnAccount,
    /// Closing a replay session on a ledger of real executions: an aborted
    /// paper replay that survived promotion, or a start from before the real
    /// account refused one. → envelope `validation`.
    #[error(
        "this replay session sits on a ledger of real executions (the real account or a live \
         workspace); settling it would fabricate fills in that journal, so its window cannot be \
         closed"
    )]
    ReplayNotClosable,
    /// Reading a replay session's open window folds its fills first, which a
    /// ledger of real executions cannot take. → envelope `validation`.
    #[error(
        "this replay session sits on a ledger of real executions (the real account or a live \
         workspace); reading its open window would fold simulated fills into that journal — see \
         'kraken session list' for its manifest instead"
    )]
    ReplayNotReadable,
    /// A second `session start` (or a `workspace reset`) while a session is
    /// still recording. → envelope `validation`.
    #[error(
        "session {session} is still recording in this scope; stop it first: kraken session stop"
    )]
    SessionActive { session: String },
    /// A run-addressed command with nothing to address. → envelope
    /// `validation`.
    #[error("no active session in this scope; start one with 'kraken session start'")]
    NoActiveSession,
    /// A session ref that resolves to nothing; names what exists. → envelope
    /// `validation`.
    #[error("session '{reference}' not found (sessions: {known})")]
    SessionNotFound { reference: String, known: String },
    /// A `--label` another run already carries — labels resolve like
    /// ordinals, so they must be unique. → envelope `validation`.
    #[error("session label '{label}' is already taken by {session}")]
    LabelTaken { label: String, session: String },
    /// A promotion evaluated but refused — the checklist rides the error so
    /// the caller (and the JSON envelope) can say exactly what is missing.
    /// → envelope `validation`, with a `checklist` field.
    #[error("workspace '{workspace}' is not promotable yet; the checklist names what is missing")]
    NotPromotable {
        workspace: String,
        checklist: Box<promote::PromotionChecklist>,
    },
    /// A live allocation the account cannot cover, refused at create or
    /// promote. → envelope `validation`.
    #[error(
        "cannot allocate {allocation} {currency} to a live workspace: {summary}",
        allocation = .backing.allocation,
        summary = .backing.summary()
    )]
    AllocationUncovered {
        currency: String,
        backing: Box<backing::Backing>,
    },
    /// A live allocation whose account balance cannot be read yet.
    /// → envelope `validation`.
    #[error(
        "cannot allocate {allocation} {currency} to a live workspace before the claim can be \
         checked: {summary}",
        allocation = .backing.allocation,
        summary = .backing.summary()
    )]
    AllocationUnchecked {
        currency: String,
        backing: Box<backing::Backing>,
    },
    /// Run artifact failure (session.json, windowed read), under the session
    /// crate's category.
    #[error(transparent)]
    Session(#[from] kraken_session::SessionError),
    /// A contract written by a newer MAJOR layout. → envelope `config`.
    #[error(
        "workspace contract version {found} is incompatible with this build (expects {expected})"
    )]
    Incompatible { found: String, expected: String },
    /// A stored contract this build cannot trust: undecodable, or naming a
    /// different workspace than its directory. → envelope `parse`.
    #[error("damaged workspace '{name}': {what}")]
    Damaged { name: String, what: String },
    /// The account journal refused an operation, under the paper engine's
    /// category.
    #[error(transparent)]
    Paper(#[from] kraken_paper::spot::SpotError),
    /// A pair the engine's grammar cannot read. → envelope `validation`.
    #[error(transparent)]
    Pair(#[from] kraken_types::SymbolError),
    /// Durable storage under the workspace failed, under the recording
    /// crate's category.
    #[error(transparent)]
    Recording(#[from] kraken_recording::Error),
    #[error(transparent)]
    Store(#[from] std::io::Error),
}

/// The shared money guard's refusal is a spec error like any other bad input.
impl From<kraken_paper::MoneyError> for WorkspaceError {
    fn from(err: kraken_paper::MoneyError) -> Self {
        Self::Spec(err.to_string())
    }
}

impl WorkspaceError {
    pub fn category(&self) -> kraken_core::ErrorCategory {
        use kraken_core::ErrorCategory;
        match self {
            Self::NotFound(_)
            | Self::Exists(_)
            | Self::Spec(_)
            | Self::MissingPaperFees
            | Self::CapitalManaged(_)
            | Self::PairNotAllowed { .. }
            | Self::RelativePrice { .. }
            | Self::NoPaperEquivalent { .. }
            | Self::NotInLiveWorkspace { .. }
            | Self::FuturesUnscoped { .. }
            | Self::SimulationOnLiveLedger { .. }
            | Self::NotReproducibleOnLiveLedger { .. }
            | Self::ReplayOnAccount
            | Self::ReplayNotClosable
            | Self::ReplayNotReadable
            | Self::SessionActive { .. }
            | Self::NoActiveSession
            | Self::SessionNotFound { .. }
            | Self::LabelTaken { .. }
            | Self::NotPromotable { .. }
            | Self::AllocationUncovered { .. }
            | Self::AllocationUnchecked { .. }
            | Self::Pair(_) => ErrorCategory::Validation,
            Self::Incompatible { .. } => ErrorCategory::Config,
            Self::Damaged { .. } => ErrorCategory::Parse,
            Self::Paper(err) => err.category(),
            Self::Recording(err) => err.category(),
            Self::Session(err) => err.category(),
            Self::Store(_) => ErrorCategory::Io,
        }
    }
}

/// The root under which all named workspaces live: `<base>/workspaces/`.
/// `base` is the config dir in production and a temp dir in tests.
pub fn workspaces_root(base: &Path) -> PathBuf {
    base.join("workspaces")
}

/// A workspace's scope root: `<base>/workspaces/<name>/`.
pub fn workspace_dir(base: &Path, name: &WorkspaceName) -> PathBuf {
    workspaces_root(base).join(name.as_ref())
}

/// Resolves scope paths without I/O; absent and `default` preserve the flat
/// layout.
pub fn scoped_base(base: &Path, workspace: Option<&WorkspaceName>) -> PathBuf {
    match workspace {
        None => base.to_path_buf(),
        Some(name) if name.is_default() => base.to_path_buf(),
        Some(name) => workspace_dir(base, name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_base_aliases_none_and_default_to_the_flat_layout() {
        let base = Path::new("/cfg");
        let default: WorkspaceName = DEFAULT_WORKSPACE.parse().expect("reserved name is valid");
        assert_eq!(scoped_base(base, None), base);
        assert_eq!(scoped_base(base, Some(&default)), base);
    }

    #[test]
    fn scoped_base_roots_a_named_workspace_one_level_under_workspaces() {
        let base = Path::new("/cfg");
        let name: WorkspaceName = "btc-momentum".parse().expect("valid name");
        assert_eq!(
            scoped_base(base, Some(&name)),
            Path::new("/cfg/workspaces/btc-momentum")
        );
    }

    #[test]
    fn error_categories_self_label_for_every_variant() {
        assert_eq!(
            WorkspaceError::NotFound("x".into()).category(),
            kraken_core::ErrorCategory::Validation
        );
        assert_eq!(
            WorkspaceError::Exists("x".into()).category(),
            kraken_core::ErrorCategory::Validation
        );
        assert_eq!(
            WorkspaceError::Spec("x".into()).category(),
            kraken_core::ErrorCategory::Validation
        );
        assert_eq!(
            WorkspaceError::CapitalManaged("x".into()).category(),
            kraken_core::ErrorCategory::Validation
        );
        assert_eq!(
            WorkspaceError::Incompatible {
                found: "2.0".into(),
                expected: "1.0".into()
            }
            .category(),
            kraken_core::ErrorCategory::Config
        );
        assert_eq!(
            WorkspaceError::Damaged {
                name: "x".into(),
                what: "y".into()
            }
            .category(),
            kraken_core::ErrorCategory::Parse
        );
    }

    /// The not-found hint is the agent skill's retry cue.
    #[test]
    fn a_missing_workspace_names_how_to_create_it() {
        assert_eq!(
            WorkspaceError::NotFound("btc-momentum".into()).to_string(),
            "Workspace 'btc-momentum' not found. Create it with 'kraken workspace create \
             btc-momentum --capital <amount> --mode paper --fee-rate <rate>'."
        );
    }

    /// The replay refusals are published envelope messages.
    #[test]
    fn the_replay_refusals_keep_their_wording() {
        assert_eq!(
            WorkspaceError::ReplayOnAccount.to_string(),
            "session start --from settles fills from recorded prices, which cannot be folded into \
             the real account's journal — run the replay inside a paper workspace (--workspace or \
             KRAKEN_WORKSPACE)"
        );
        assert_eq!(
            WorkspaceError::ReplayNotClosable.to_string(),
            "this replay session sits on a ledger of real executions (the real account or a live \
             workspace); settling it would fabricate fills in that journal, so its window cannot \
             be closed"
        );
        assert_eq!(
            WorkspaceError::ReplayNotReadable.to_string(),
            "this replay session sits on a ledger of real executions (the real account or a live \
             workspace); reading its open window would fold simulated fills into that journal — \
             see 'kraken session list' for its manifest instead"
        );
    }

    #[test]
    fn an_unsupported_paper_verb_names_the_promotion_path() {
        let err = WorkspaceError::NoPaperEquivalent {
            what: "withdraw".into(),
            workspace: "w1".into(),
        };
        assert!(err.to_string().contains("workspace promote"), "{err}");
    }

    /// Regression: a live workspace's refusal told the user to promote it,
    /// which only a paper workspace can be.
    #[test]
    fn an_unsupported_live_verb_points_to_the_real_account_not_promotion() {
        let err = WorkspaceError::NotInLiveWorkspace {
            what: "wallet-transfer".into(),
            workspace: "w1".into(),
        };
        assert_eq!(
            err.to_string(),
            "wallet-transfer is not available in a live workspace (workspace 'w1'). Unset \
             KRAKEN_WORKSPACE to use it on the real account."
        );
    }
}
