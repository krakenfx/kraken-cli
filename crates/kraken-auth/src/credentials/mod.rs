//! The keys that the CLI signs with: where they are stored, which one is
//! active, and how a flag or an env var overrides them.

mod auth_table;
mod credential;
mod engine;
mod key_pair;
mod private_file;
mod resolve;
mod secret_input;
mod store;
mod stored;
mod stored_keys;
mod usable_secret;

pub(crate) use credential::has_expired;
pub use credential::{CredentialSource, Credentials};
pub use engine::{Engine, EnvNames};
pub use key_pair::KeyPair;
pub use private_file::write as write_private_file;
pub use resolve::{KeyTiers, Supplied};
pub use secret_input::{SecretSource, read_secret};
pub use store::CredentialStore;
pub use stored::{KeySlot, LoginKey, StoredAuth};
pub use stored_keys::StoredKeys;
pub use usable_secret::is_usable_secret;
