#![doc = include_str!("../README.md")]

mod app;
mod experiment;
mod hash;
mod plan;
mod replay;
mod score;
mod store;
mod trades;
mod window;

pub use app::{Comparison, Judged, Lab, OutcomeResult, ScoredSession, SessionResult};
pub use experiment::{Check, Criteria, Experiment, PlannedSession, SessionPlan, Verdict};
pub use hash::sha256_file;
// The planner types cross upward (the CLI renders `NextAction`), but the
// planner and the store are orchestration primitives the `Lab` facade owns:
// the binary reaches them only through `Lab`, so `next_action`/`freeze`/`load`/
// `discover_sessions` stay crate-internal and the seam is enforced by the compiler.
pub use plan::{NextAction, NextState, SessionObservation, SessionStatus};
pub use replay::{Curve, Point, Replay, replay};
pub use score::{CurveSummary, Metrics, ScoreSource, Scorecard, TradeStats, score};
pub use store::{SessionRef, experiments_root};
pub use window::parse_window;

pub type Result<T, E = LabError> = std::result::Result<T, E>;

/// The lab layer's failure modes, each under [`LabError::category`].
#[derive(Debug, thiserror::Error)]
pub enum LabError {
    /// A window with no account epoch — folding from a default account would
    /// fabricate an equity line for money that never existed.
    /// → envelope `validation`.
    #[error("session '{session}' has no paper account epoch in its window; nothing to replay")]
    NoEpoch { session: String },
    /// A frozen experiment that doesn't exist. → envelope `validation`.
    #[error("experiment '{0}' not found; run 'kraken lab new {0}' first")]
    ExperimentNotFound(String),
    /// A freeze under a name already sealed — a spec is immutable by design.
    /// → envelope `validation`.
    #[error(
        "experiment '{0}' already exists; a frozen spec is immutable — choose a new name or show \
         it with 'kraken lab show {0}'"
    )]
    ExperimentExists(String),
    /// A spec the lab refuses to freeze (bad name, no hypothesis, no
    /// criteria). → envelope `validation`.
    #[error("{0}")]
    Spec(String),
    /// Stored lab data (an experiment file) the schema can't decode — or
    /// whose frozen hash no longer matches. → envelope `parse`.
    #[error("{0}")]
    Damaged(String),
    /// Filesystem failure around the lab's store. → envelope `io`.
    #[error(transparent)]
    Store(#[from] std::io::Error),
    /// A recording the plan resolution touched (a replay tape ref, its
    /// catalog entry, or its frames) could not be read, under the recording
    /// crate's category.
    #[error(transparent)]
    Recording(#[from] kraken_recording::Error),
    /// Reading a session's timeline failed, under the session crate's
    /// category.
    #[error(transparent)]
    Session(#[from] kraken_session::SessionError),
    /// A scorecard's explain-pnl input failed, under the replay crate's
    /// category.
    #[error(transparent)]
    Replay(#[from] kraken_replay::ReplayError),
}

impl LabError {
    /// Also labels a failed comparison column ("validation: …"), so the column
    /// and the envelope always agree.
    pub fn category(&self) -> kraken_core::ErrorCategory {
        use kraken_core::ErrorCategory;
        match self {
            Self::NoEpoch { .. }
            | Self::ExperimentNotFound(_)
            | Self::ExperimentExists(_)
            | Self::Spec(_) => ErrorCategory::Validation,
            Self::Damaged(_) => ErrorCategory::Parse,
            Self::Store(_) => ErrorCategory::Io,
            Self::Recording(err) => err.category(),
            Self::Session(err) => err.category(),
            Self::Replay(err) => err.category(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_core::ErrorCategory;

    /// Regression: the lab labelled every recording failure `io` while the
    /// envelope said `validation` for a refused one.
    #[test]
    fn a_rejected_recording_is_a_validation_failure() {
        let rejected = LabError::Recording(kraken_recording::Error::Rejected("in use".into()));
        assert_eq!(rejected.category(), ErrorCategory::Validation);
    }

    /// A paper refusal inside the replay fold keeps the engine's category,
    /// which the lab once flattened to `io`.
    #[test]
    fn a_replayed_paper_refusal_keeps_the_engines_category() {
        let refused = LabError::Replay(kraken_replay::ReplayError::Paper(
            kraken_paper::spot::SpotError::NotInitialized,
        ));
        assert_eq!(refused.category(), ErrorCategory::Validation);
    }
}
