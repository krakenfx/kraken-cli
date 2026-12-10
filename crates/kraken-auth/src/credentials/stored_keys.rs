use super::{CredentialStore, Credentials, Engine, StoredAuth, resolve::resolve_stored};
use std::cell::OnceCell;

/// The stored keys, read on first use only, so a flag or env key costs no read.
/// The default holds no key and reads no file.
#[derive(Default)]
pub struct StoredKeys {
    store: Option<CredentialStore>,
    read: OnceCell<StoredAuth>,
}

impl StoredKeys {
    /// The keys in `store`. A file that cannot be read gives a warning and no
    /// key, so the commands that need no key still run.
    pub fn new(store: CredentialStore) -> Self {
        Self {
            store: Some(store),
            read: OnceCell::new(),
        }
    }

    /// The futures key, or the active Spot key.
    pub(crate) fn credentials(&self, engine: Engine) -> Option<Credentials> {
        resolve_stored(engine, self.read.get_or_init(|| self.load()))
    }

    fn load(&self) -> StoredAuth {
        let Some(store) = &self.store else {
            return StoredAuth::default();
        };
        store.load().unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the stored API keys");
            StoredAuth::default()
        })
    }
}

/// Keys already in hand, read from no file.
impl From<StoredAuth> for StoredKeys {
    fn from(stored: StoredAuth) -> Self {
        Self {
            store: None,
            read: OnceCell::from(stored),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_file_reads_as_no_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "not = [valid toml").unwrap();
        let stored = StoredKeys::new(CredentialStore::new(path));
        assert!(stored.credentials(Engine::Spot).is_none());
    }
}
