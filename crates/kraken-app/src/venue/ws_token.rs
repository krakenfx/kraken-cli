//! The Spot WS clients' token source: a signed `GetWebSocketsToken` on the Spot
//! REST client, built by the venues into every Spot stream and request client.

use super::{SignedIn, ensure_unexpired};
use crate::errors::KrakenError;
use kraken_rest::spot::{SpotAccount, ws_token::WebSocketsTokenQuery};
use kraken_ws::{BoxFuture, Minted, TokenSource};
use secrecy::ExposeSecret as _;
use std::sync::{Mutex, PoisonError};

pub(super) struct SpotTokenSource {
    /// Re-mints sign without the second factor. A TOTP is valid for seconds,
    /// so replaying it on a reconnect hours later can only fail — and the
    /// server's "otp required" on the retry names the real problem, where a
    /// replayed stale code reads as a bad key.
    renewal: SignedIn<SpotAccount>,
    /// The account with its `--otp`, taken by the first mint.
    /// `std::sync::Mutex`: taken and released before any await.
    first: Mutex<Option<SpotAccount>>,
}

impl SpotTokenSource {
    pub(super) fn new(SignedIn { client, source }: SignedIn<SpotAccount>) -> Self {
        Self {
            renewal: SignedIn {
                client: client.clone().with_otp(None),
                source,
            },
            first: Mutex::new(Some(client)),
        }
    }
}

impl TokenSource for SpotTokenSource {
    fn fetch(&self) -> BoxFuture<kraken_core::error::Result<Minted>> {
        if let Err(expired) = ensure_unexpired(self.renewal.source) {
            let refused = expired.into_mint_error();
            return Box::pin(async { Err(refused) });
        }
        // An owned account keeps the future `'static`, borrowing none of `self`.
        let account = self
            .first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| self.renewal.client.clone());
        Box::pin(async move {
            tracing::debug!(endpoint = "GetWebSocketsToken", "minting ws token");
            let minted = account
                .sign(&WebSocketsTokenQuery::default())
                .await
                .map_err(|e| KrakenError::from(e).into_mint_error())?;
            Ok(Minted {
                token: minted.token.expose_secret().to_owned(),
                // Server-stated lifetime; the cache prefers it over its fallback.
                expires_in: minted.expires.map(std::time::Duration::from_secs),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::SIGN_IN_KEY_EXPIRED;
    use kraken_auth::CredentialSource;
    use kraken_core::error::Error as WsError;

    fn account(url: Option<String>, source: CredentialSource) -> SignedIn<SpotAccount> {
        use kraken_rest::{Auth, ClientOptions, Transport, spot::SpotRest};
        use secrecy::SecretString;
        let secret = SecretString::from("dGVzdF9zZWNyZXRfa2V5X2J5dGVzXzMyX2NoYXJzISE=");
        let client = SpotRest::new(Transport::new(&ClientOptions::default()).unwrap(), url)
            .authenticate(Auth::new(SecretString::from("key"), &secret).unwrap());
        SignedIn { client, source }
    }

    #[tokio::test]
    async fn an_expired_login_key_mints_no_token_and_says_why() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let expired = CredentialSource::SignIn {
            valid_until: chrono::Utc::now() - chrono::Duration::minutes(1),
        };
        let source = SpotTokenSource::new(account(Some(server.uri()), expired));
        let Err(WsError::TokenRejected(reason)) = source.fetch().await else {
            panic!("an expired key must not mint a token");
        };
        assert_eq!(reason, SIGN_IN_KEY_EXPIRED);
    }

    #[tokio::test]
    async fn only_the_first_mint_spends_the_one_time_password() {
        use secrecy::SecretString;
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

        let server = MockServer::start().await;
        Mock::given(path("/0/private/GetWebSocketsToken"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "error": [], "result": {"token": "t", "expires": 900}
            })))
            .mount(&server)
            .await;
        let SignedIn { client, source } = account(Some(server.uri()), CredentialSource::Env);
        let source = SpotTokenSource::new(SignedIn {
            client: client.with_otp(Some(SecretString::from("123456"))),
            source,
        });
        source.fetch().await.unwrap();
        source.fetch().await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let otp = |i: usize| {
            let body: serde_json::Value = serde_json::from_slice(&requests[i].body).unwrap();
            body.get("otp").cloned()
        };
        assert_eq!(otp(0), Some(serde_json::json!("123456")));
        assert_eq!(otp(1), None, "a replayed TOTP can only fail");
    }
}
