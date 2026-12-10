//! The futures account's JSON state file.

use super::{
    FuturesError, Result,
    account::{AccountTerms, TermsUpdate},
    engine::MarginAccount,
};
use kraken_recording::{FileLock, write_json_atomic};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The layout this build writes. 0.4.x and 0.5.x wrote a bare account with
/// no `format`, which is how `load` tells them apart.
const FORMAT: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Document<A> {
    format: u32,
    account: A,
}

/// Reads only `format`, so the right reader names the real failure.
#[derive(Deserialize)]
struct Layout {
    format: Option<u32>,
}

/// Where the file lives is the caller's policy. Overlapping commands are a
/// conflict, refused rather than queued.
#[derive(Debug, Clone)]
pub struct StateFile {
    path: PathBuf,
}

impl StateFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens the account; refused when one already exists.
    pub fn init(&self, terms: &AccountTerms) -> Result<()> {
        let _lock = self.lock()?;
        if self.path.exists() {
            return Err(FuturesError::AlreadyInitialized);
        }
        self.save(&MarginAccount::new(terms))
    }

    /// Starts over at the starting terms with `update` applied. Also the way
    /// out of an unreadable state file when the caller supplies a new fee rate.
    pub fn reset(&self, update: TermsUpdate) -> Result<AccountTerms> {
        let _lock = self.lock()?;
        let terms = match self.load() {
            Ok(account) => account.reset_terms(update)?,
            Err(err @ (FuturesError::Unreadable(_) | FuturesError::UnknownFormat { .. })) => {
                let rate = update.fee_rate.ok_or(err)?;
                update.apply_to(AccountTerms::with_fee_rate(rate))?
            }
            Err(err) => return Err(err),
        };
        self.save(&MarginAccount::new(&terms))?;
        Ok(terms)
    }

    /// Hold the returned guard across every load and save of one command.
    pub(crate) fn lock(&self) -> Result<FileLock> {
        Ok(FileLock::acquire(&self.path, "Futures paper state")?)
    }

    pub(crate) fn load(&self) -> Result<MarginAccount> {
        if !self.path.exists() {
            return Err(FuturesError::NotInitialized);
        }
        let data = fs::read_to_string(&self.path)?;
        let layout: Layout = serde_json::from_str(&data).map_err(FuturesError::Unreadable)?;
        match layout.format {
            // A 0.4.x or 0.5.x file is carried over; the next save rewrites it.
            None => MarginAccount::from_legacy(&data),
            Some(FORMAT) => serde_json::from_str::<Document<MarginAccount>>(&data)
                .map(|document| document.account)
                .map_err(FuturesError::Unreadable),
            Some(found) => Err(FuturesError::UnknownFormat { found }),
        }
    }

    pub(crate) fn save(&self, account: &MarginAccount) -> Result<()> {
        let document = Document {
            format: FORMAT,
            account,
        };
        Ok(write_json_atomic(&self.path, &document)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::futures::account::AccountTerms;
    use rust_decimal_macros::dec;

    fn store_in(dir: &tempfile::TempDir) -> StateFile {
        StateFile::new(dir.path().join("paper").join("futures_state.json"))
    }

    #[test]
    fn money_past_seventeen_significant_digits_round_trips_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let mut account = MarginAccount::new(&AccountTerms::with_fee_rate(crate::Rate::ZERO));
        account.collateral = dec!(12345.678901234567890123);
        store.save(&account).unwrap();
        assert_eq!(store.load().unwrap(), account);
    }

    #[test]
    fn a_missing_file_is_an_uninitialized_account() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            store_in(&dir).load(),
            Err(FuturesError::NotInitialized)
        ));
    }

    fn write(store: &StateFile, data: &str) {
        fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        fs::write(store.path(), data).unwrap();
    }

    #[test]
    fn a_file_in_another_format_is_unreadable_not_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        write(&store, r#"{"balance": "lost"}"#);
        assert!(matches!(store.load(), Err(FuturesError::Unreadable(_))));
    }

    #[test]
    fn a_0_5_file_loads_and_its_next_save_is_the_current_format() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        write(&store, include_str!("engine/fixtures/state-v0.5.1.json"));
        let account = store.load().unwrap();
        assert_eq!((account.open_orders.len(), account.positions.len()), (4, 2));

        store.save(&account).unwrap();
        let saved: Document<MarginAccount> =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(saved.format, FORMAT);
        assert_eq!(saved.account, account);
    }

    #[test]
    fn a_refused_0_5_file_names_its_own_cause() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let legacy = include_str!("engine/fixtures/state-v0.5.1.json");
        write(
            &store,
            &legacy.replacen(r#""PF_XBTUSD": 10.0"#, r#""PF_XBTUSD": 500.0"#, 1),
        );
        let err = store.load().unwrap_err();
        assert!(err.to_string().contains("got 500"), "{err}");
    }

    #[test]
    fn a_file_from_a_newer_build_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        write(&store, r#"{"format": 3, "account": {}}"#);
        assert!(matches!(
            store.load(),
            Err(FuturesError::UnknownFormat { found: 3 })
        ));
    }
}
