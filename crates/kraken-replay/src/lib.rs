#![doc = include_str!("../README.md")]

mod explain;
mod mark;
mod playback;
mod quotes;
mod source;

pub use explain::{
    explain_pnl,
    report::{
        Anchor, ComponentKind, ComponentLine, Coverage, EndMarkSource, MissedFill,
        MissedFillSection, MissedOutcome, OriginSlice, PnlReport, SymbolWindow, TradeLine,
        WindowSummary,
    },
};
pub use mark::Table as MarkTable;
pub use playback::{MAX_SPEED, MIN_SPEED, PlaybackClock, replay_events};
pub use quotes::{ReplayQuotes, opening_valuation};
pub use source::resolve_source_path;

pub type Result<T, E = ReplayError> = std::result::Result<T, E>;

/// The replay layer's failure modes, each under [`ReplayError::category`].
#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    /// A run with no final summary to anchor a P&L explanation on. The
    /// hint is byte-stable — it is the agent skill's retry cue.
    /// → envelope `validation`.
    #[error(
        "session '{session}' has no final summary to anchor on; run 'kraken session stop' first"
    )]
    NotStopped { session: String },
    /// Journal records newer than this build can read: a P&L decomposed
    /// from a partial account track would report confident, wrong numbers.
    /// → envelope `config`.
    #[error(
        "{skipped} account journal record(s) are newer than this build supports and were not \
         read; a P&L decomposed from a partial journal would be wrong; upgrade kraken"
    )]
    NewerJournal { skipped: usize },
    /// A journal with no `Initialized`/`Reset` to anchor the final epoch on.
    /// → envelope `validation`.
    #[error(
        "session '{session}' has no account initialization on its journal to anchor a final epoch \
         on"
    )]
    NoEpoch { session: String },
    /// A source ref that resolves to no JSONL file (missing, or DuckDB-only).
    /// → envelope `validation`.
    #[error("{0}")]
    Source(String),
    /// The playback sink failed. → envelope `io`.
    #[error(transparent)]
    Emit(#[from] std::io::Error),
    /// Rendering an event for emission failed. → envelope `parse`.
    #[error(transparent)]
    Render(#[from] serde_json::Error),
    /// The source tape, its catalog entry or the cursor write failed, under
    /// the recording crate's category.
    #[error(transparent)]
    Recording(#[from] kraken_recording::Error),
    /// The paper account the fold settles fills into refused or failed, under
    /// the paper engine's category.
    #[error(transparent)]
    Paper(#[from] kraken_paper::spot::SpotError),
    /// No mark for the symbol at this tape position yet: a market order
    /// priced here would invent a price. → envelope `validation`.
    #[error(
        "no recorded {symbol} mark at this tape position yet; wait for the replay to reach a \
         price frame (source {tape})"
    )]
    NoMark {
        symbol: kraken_types::Symbol,
        tape: String,
    },
    /// The venue cursor file is unreadable. → envelope `io`.
    #[error(transparent)]
    CursorIo(std::io::Error),
    /// The venue cursor file holds no valid cursor. → envelope `parse`.
    #[error("damaged venue cursor: {0}")]
    DamagedCursor(serde_json::Error),
}

impl ReplayError {
    pub fn category(&self) -> kraken_core::ErrorCategory {
        use kraken_core::ErrorCategory;
        match self {
            Self::NotStopped { .. }
            | Self::NoEpoch { .. }
            | Self::Source(_)
            | Self::NoMark { .. } => ErrorCategory::Validation,
            Self::NewerJournal { .. } => ErrorCategory::Config,
            Self::Emit(_) | Self::CursorIo(_) => ErrorCategory::Io,
            Self::Render(_) | Self::DamagedCursor(_) => ErrorCategory::Parse,
            Self::Recording(err) => err.category(),
            Self::Paper(err) => err.category(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The agent skill retries on this hint.
    #[test]
    fn an_unstopped_session_names_the_stop_command() {
        let err = ReplayError::NotStopped {
            session: "s1".into(),
        };
        assert_eq!(
            err.to_string(),
            "session 's1' has no final summary to anchor on; run 'kraken session stop' first"
        );
    }

    /// The fold's refusal text is what an agent retries on.
    #[test]
    fn a_missing_mark_says_to_wait_for_a_price_frame() {
        let err = ReplayError::NoMark {
            symbol: kraken_types::Symbol::from_wire("BTC/USD").unwrap(),
            tape: "tape:t".into(),
        };
        assert_eq!(
            err.to_string(),
            "no recorded BTC/USD mark at this tape position yet; wait for the replay to reach a \
             price frame (source tape:t)"
        );
    }

    #[test]
    fn a_damaged_cursor_says_what_is_damaged() {
        let err = ReplayError::DamagedCursor(serde_json::from_str::<u8>("{").unwrap_err());
        assert!(
            err.to_string().starts_with("damaged venue cursor: "),
            "{err}"
        );
    }
}
