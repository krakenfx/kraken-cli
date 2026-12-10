//! The private feeds' authentication: on every connection the client asks for
//! a challenge, the application signs it, and the subscribe carries both, per
//! <https://docs.kraken.com/api/docs/guides/futures-websockets/#sign-challenge>.

use std::time::Duration;

/// How long the venue may take to answer a challenge request before the
/// subscribe fails.
pub(super) const CHALLENGE_TIMEOUT: Duration = Duration::from_secs(10);

/// Implemented by the application, so this crate never holds the API secret.
pub trait ChallengeSigner: Send + Sync {
    /// The API key the challenge is requested for.
    fn api_key(&self) -> &str;

    /// `base64(HMAC-SHA512(secret, SHA256(challenge)))`.
    fn sign(&self, challenge: &str) -> Result<String, SigningFailed>;
}

/// The signer could not sign; carries its reason.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct SigningFailed(pub String);
