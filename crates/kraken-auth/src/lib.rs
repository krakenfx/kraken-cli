#![doc = include_str!("../README.md")]
// Tests use unwrap, expect and panic. The workspace lints deny them elsewhere.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod credentials;
mod error;
mod login;
mod oauth;

pub use credentials::{
    CredentialSource, CredentialStore, Credentials, Engine, EnvNames, KeyPair, KeySlot, KeyTiers,
    LoginKey, SecretSource, StoredAuth, StoredKeys, Supplied, is_usable_secret, read_secret,
    write_private_file,
};
pub use error::{Error, KeyMismatch, Result};
pub use login::{ReplacedKey, SavedLogin, save_login_key};
pub use oauth::{
    ApiKey, AuthClient, ClientId, Config, Endpoints, Grant, KeyLifetime, KeyName, PendingLogin,
    Permission, Permissions,
};
