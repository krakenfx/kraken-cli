//! The crate's failure modes. Deliberately three-way — "you may not"
//! (`Rejected`), "your data is broken" (`Damaged`), "the machine failed"
//! (`Engine`/`Io`) — because that is the distinction consumers route on:
//! retry policy, user messaging, and the CLI's stable envelope categories
//! all map onto it one-to-one. (Plain names, not links: `Engine` only
//! exists under the `duckdb` feature, and a doc link to a gated variant
//! breaks the doc build without it.)

/// Alias for the recording layer, like `io::Result`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A store that can't be opened or written as asked: held by another
    /// process, missing, foreign, or version-incompatible. Refused up front —
    /// nothing was read or written.
    #[error("{0}")]
    Rejected(String),
    /// Content the schema contract can't decode — or a value it can't store.
    #[error("{0}")]
    Damaged(String),
    /// The embedded engine failed — local I/O from the caller's perspective.
    #[cfg(feature = "duckdb")]
    #[error(transparent)]
    Engine(#[from] duckdb::Error),
    /// Filesystem failure around the store (parent dirs, locks, sidecars).
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    pub fn category(&self) -> kraken_core::ErrorCategory {
        use kraken_core::ErrorCategory;
        match self {
            Self::Rejected(_) => ErrorCategory::Validation,
            Self::Damaged(_) => ErrorCategory::Parse,
            #[cfg(feature = "duckdb")]
            Self::Engine(_) => ErrorCategory::Io,
            Self::Io(_) => ErrorCategory::Io,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_core::ErrorCategory;

    /// Callers route on the three-way split, so each side keeps its own code.
    #[test]
    fn each_failure_mode_has_its_own_category() {
        assert_eq!(
            Error::Rejected("in use".into()).category(),
            ErrorCategory::Validation
        );
        assert_eq!(
            Error::Damaged("bad line".into()).category(),
            ErrorCategory::Parse
        );
        assert_eq!(
            Error::Io(std::io::Error::other("disk gone")).category(),
            ErrorCategory::Io
        );
    }
}
