#![doc = include_str!("README.md")]

mod endpoints;
mod factory;
mod feed_error;
mod feedback;
mod futures;
mod futures_ws;
mod oauth;
mod rest_bridge;
mod rest_error;
mod spot;
mod ws_token;

use crate::errors::{KrakenError, Result, SIGN_IN_KEY_EXPIRED};
pub(crate) use endpoints::{
    Endpoints, FEEDBACK_URL, SpotStreamUrls, StreamEndpoints, production_api_urls,
};
pub(crate) use factory::{AttributionConsent, TlsPolicy, VenueConfig, Venues};
pub(crate) use futures::Market as FuturesMarket;
use kraken_auth::{CredentialSource, Credentials, Engine, EnvNames, KeyTiers, StoredKeys};
use kraken_rest::{
    Auth, RestError, Transport,
    futures::{self as futures_rest, FuturesAccount, FuturesRest, history::AccountLogCsv},
    spot::{self as spot_rest, SpotAccount, SpotRest, account::RetrieveExport},
};
/// The stream events a WS client hands out, named here so callers never import
/// kraken-ws.
pub(crate) use kraken_ws::{
    AbortCause, Event,
    futures::{FeedEvent, FeedFrame},
};
pub(crate) use oauth::OAuthSettings;
pub(crate) use rest_bridge::pair_class;
use secrecy::SecretString;
pub(crate) use spot::{Market as SpotMarket, TickerSelection};
use std::sync::Arc;

/// A venue's public client, able to sign in to an account.
pub(crate) trait SignIn: Clone {
    type Account: Clone;
    const ENGINE: Engine;

    /// `otp` is Spot's static second factor; Futures has none.
    fn sign_in(&self, auth: Arc<Auth>, otp: Option<SecretString>) -> Self::Account;
    /// `account`, signing on this client.
    fn re_sign(&self, account: &Self::Account) -> Self::Account;
    fn with_transport(&self, transport: Transport) -> Self;
}

impl SignIn for SpotRest {
    type Account = SpotAccount;
    const ENGINE: Engine = Engine::Spot;

    fn sign_in(&self, auth: Arc<Auth>, otp: Option<SecretString>) -> SpotAccount {
        self.authenticate(auth).with_otp(otp)
    }

    fn with_transport(&self, transport: Transport) -> Self {
        SpotRest::with_transport(self, transport)
    }

    fn re_sign(&self, account: &SpotAccount) -> SpotAccount {
        account.on(self)
    }
}

impl SignIn for FuturesRest {
    type Account = FuturesAccount;
    const ENGINE: Engine = Engine::Futures;

    fn sign_in(&self, auth: Arc<Auth>, _otp: Option<SecretString>) -> FuturesAccount {
        self.authenticate(auth)
    }

    fn with_transport(&self, transport: Transport) -> Self {
        FuturesRest::with_transport(self, transport)
    }

    fn re_sign(&self, account: &FuturesAccount) -> FuturesAccount {
        account.on(self)
    }
}

/// A private request of the engine whose signed-in client is `A`.
trait Signed<A> {
    type Reply;

    async fn send(&self, account: &A) -> std::result::Result<Self::Reply, RestError>;
}

impl<E: spot_rest::Endpoint<Access = spot_rest::Private>> Signed<SpotAccount> for E {
    type Reply = E::Response;

    async fn send(&self, account: &SpotAccount) -> std::result::Result<E::Response, RestError> {
        account.sign(self).await
    }
}

impl<E: futures_rest::Endpoint<Access = futures_rest::Private>> Signed<FuturesAccount> for E {
    type Reply = E::Response;

    async fn send(&self, account: &FuturesAccount) -> std::result::Result<E::Response, RestError> {
        account.sign(self).await
    }
}

/// A private request whose success body is a file, not a reply.
trait Download<A> {
    type File;

    async fn fetch(&self, account: &A) -> std::result::Result<Self::File, RestError>;
}

impl Download<SpotAccount> for RetrieveExport {
    type File = Vec<u8>;

    async fn fetch(&self, account: &SpotAccount) -> std::result::Result<Vec<u8>, RestError> {
        account.download(self).await
    }
}

impl Download<FuturesAccount> for AccountLogCsv {
    type File = String;

    async fn fetch(&self, account: &FuturesAccount) -> std::result::Result<String, RestError> {
        account.download(self).await
    }
}

#[derive(Clone)]
pub(crate) struct Venue<R: SignIn> {
    rest: R,
    key: Option<Keyed<R::Account>>,
}

/// The key a venue resolved, and the account it signs as.
#[derive(Clone)]
struct Keyed<A> {
    /// Kept so a REPL line, or a stored-key refresh, ranks it as its session's.
    credentials: Credentials,
    /// `Err` names why the secret cannot sign. Raised only when a private
    /// command asks, so a public command still runs beside a broken secret.
    account: std::result::Result<A, String>,
}

impl<A> Keyed<A> {
    fn sign_in<R: SignIn<Account = A>>(
        rest: &R,
        credentials: Credentials,
        otp: Option<&SecretString>,
    ) -> Self {
        // A sign-in key has no 2FA, so it never sends the password.
        let otp = match credentials.source {
            CredentialSource::SignIn { .. } => None,
            CredentialSource::Flag | CredentialSource::Env | CredentialSource::Config => {
                otp.cloned()
            }
        };
        let account = Auth::new(credentials.api_key.clone(), &credentials.api_secret)
            .map(|auth| rest.sign_in(Arc::new(auth), otp))
            .map_err(|err| match err {
                RestError::Signing(reason) => reason,
                other => other.to_string(),
            });
        Self {
            credentials,
            account,
        }
    }

    fn source(&self) -> CredentialSource {
        self.credentials.source
    }

    /// The account a signed call uses, or the refusal it would get.
    fn signer(&self) -> Result<&A> {
        let account = self
            .account
            .as_ref()
            .map_err(|reason| KrakenError::Auth(reason.clone()))?;
        ensure_unexpired(self.source())?;
        Ok(account)
    }
}

/// A signed-in account and the source of its key, as a WS token source keeps
/// them.
#[derive(Clone)]
struct SignedIn<A> {
    client: A,
    source: CredentialSource,
}

/// Checked before every signed call and every token mint, so an expired
/// sign-in key is refused with the reason, not with Kraken's "Invalid key".
fn ensure_unexpired(source: CredentialSource) -> Result<()> {
    if source.is_expired() {
        return Err(KrakenError::Auth(SIGN_IN_KEY_EXPIRED.into()));
    }
    Ok(())
}

impl<R: SignIn> Venue<R> {
    /// Signed in with the key `tiers` rank first, its requests carrying `otp`.
    pub(crate) fn resolve(
        rest: R,
        tiers: KeyTiers,
        otp: Option<&SecretString>,
        stored: &StoredKeys,
    ) -> Self {
        Self::new(rest, tiers.resolve(R::ENGINE, stored), otp)
    }

    fn new(rest: R, key: Option<Credentials>, otp: Option<&SecretString>) -> Self {
        let key = key.map(|credentials| Keyed::sign_in(&rest, credentials, otp));
        Self { rest, key }
    }

    /// This venue with its key ranked again: a flag or env key stays, and a
    /// stored key is read anew.
    pub(crate) fn with_current_stored_key(
        &self,
        otp: Option<&SecretString>,
        stored: &StoredKeys,
    ) -> Self {
        let tiers = KeyTiers {
            session: self.key().cloned(),
            ..KeyTiers::default()
        };
        Self::resolve(self.rest.clone(), tiers, otp, stored)
    }

    pub(crate) fn rest(&self) -> &R {
        &self.rest
    }

    /// The key this venue resolved, whatever its source.
    pub(crate) fn key(&self) -> Option<&Credentials> {
        self.key.as_ref().map(|key| &key.credentials)
    }

    /// The error a call needing the key would give, before anything is asked
    /// or sent.
    fn ensure_signed_in(&self) -> Result<()> {
        self.signed_in().map(|_| ())
    }

    pub(crate) fn signed_in(&self) -> Result<&R::Account> {
        self.keyed()?.signer()
    }

    pub(crate) fn source(&self) -> Result<CredentialSource> {
        let key = self.keyed()?;
        key.signer()?;
        Ok(key.source())
    }

    async fn sign<E: Signed<R::Account>>(&self, request: &E) -> Result<E::Reply> {
        Ok(request.send(self.signed_in()?).await?)
    }

    async fn download<F: Download<R::Account>>(&self, request: &F) -> Result<F::File> {
        Ok(request.fetch(self.signed_in()?).await?)
    }

    /// The key that wins resolution, malformed or not, so a broken env key is
    /// still reported as the override. `None` without a key, or when it is an
    /// expired sign-in key.
    pub(crate) fn source_in_use(&self) -> Option<CredentialSource> {
        self.key
            .as_ref()
            .map(Keyed::source)
            .filter(|source| !source.is_expired())
    }

    /// For a stream that runs without an account: only its private feeds would
    /// notice a broken secret, so it is reported here. An expired key is kept:
    /// its token mint names the reason.
    fn optional_signed_in(&self) -> Option<SignedIn<R::Account>> {
        let key = self.key.as_ref()?;
        match &key.account {
            Ok(client) => Some(SignedIn {
                client: client.clone(),
                source: key.source(),
            }),
            Err(reason) => {
                tracing::warn!(
                    engine = R::ENGINE.label(),
                    reason,
                    "API secret unusable; private feeds are unavailable"
                );
                None
            }
        }
    }

    /// This venue on other handles of its pool: `public` for unsigned requests,
    /// `signing` for its key's.
    pub(crate) fn on_transports(&self, public: &Transport, signing: &Transport) -> Self {
        let signing = self.rest.with_transport(signing.clone());
        let key = self.key.as_ref().map(|key| Keyed {
            credentials: key.credentials.clone(),
            account: key
                .account
                .as_ref()
                .map(|account| signing.re_sign(account))
                .map_err(Clone::clone),
        });
        Self {
            rest: self.rest.with_transport(public.clone()),
            key,
        }
    }

    fn keyed(&self) -> Result<&Keyed<R::Account>> {
        self.key
            .as_ref()
            .ok_or_else(|| missing_credentials(R::ENGINE))
    }
}

#[cfg(test)]
impl Venue<SpotRest> {
    pub(crate) fn otp(&self) -> Option<SecretString> {
        self.key.as_ref()?.account.as_ref().ok()?.otp().cloned()
    }
}

fn missing_credentials(engine: Engine) -> KrakenError {
    let EnvNames {
        key: key_env,
        secret: secret_env,
    } = engine.env_names();
    let login = match engine {
        Engine::Spot => "Run `kraken auth login`, use",
        Engine::Futures => "Use",
    };
    KrakenError::Auth(format!(
        "No {} API credentials found. {login} `kraken auth set`, or set {key_env} / {secret_env} \
         env vars.",
        engine.label()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::test_support::{mount_at, mount_private, test_secret},
        errors::ErrorCategory,
    };
    use base64::Engine as _;
    use chrono::{Duration, Utc};
    use kraken_auth::{KeyPair, StoredAuth};
    use kraken_rest::{ClientOptions, Transport};
    use secrecy::ExposeSecret;
    use wiremock::MockServer;

    fn spot(url: &str) -> SpotRest {
        let transport = Transport::new(&ClientOptions::default()).unwrap();
        SpotRest::new(transport, Some(url.into()))
    }

    fn credentials(secret: &str, source: CredentialSource) -> Credentials {
        Credentials {
            api_key: SecretString::from("key"),
            api_secret: SecretString::from(secret.to_owned()),
            source,
        }
    }

    /// A store holding only your API key `key`, so no test reads the real file.
    fn stored_own_key(key: &str) -> StoredKeys {
        let mut stored = StoredAuth::default();
        stored.set_own(KeyPair::new(key, test_secret()));
        StoredKeys::from(stored)
    }

    fn otp() -> SecretString {
        SecretString::from("123456")
    }

    /// The `otp` field of the one `Balance` request `venue` signs.
    async fn sent_otp(venue: &Venue<SpotRest>, server: &MockServer) -> Option<serde_json::Value> {
        venue.account().balances().await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        body.get("otp").cloned()
    }

    #[tokio::test]
    async fn a_malformed_secret_fails_only_the_private_call() {
        let server = MockServer::start().await;
        mount_at(&server, "/0/public/Time", None, "spot/Time.json").await;
        let venue = Venue::new(
            spot(&server.uri()),
            Some(credentials("not base64!", CredentialSource::Env)),
            None,
        );

        venue.market().server_time().await.unwrap();
        let refused = venue.account().balances().await.unwrap_err();

        assert_eq!(refused.category(), ErrorCategory::Auth, "{refused}");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert!(venue.optional_signed_in().is_none(), "a stream runs public");
    }

    #[test]
    fn a_malformed_env_key_is_still_the_key_in_use() {
        let venue = Venue::new(
            spot("https://a"),
            Some(credentials("not base64!", CredentialSource::Env)),
            None,
        );
        assert_eq!(venue.source_in_use(), Some(CredentialSource::Env));
    }

    #[tokio::test]
    async fn a_stored_key_sends_the_one_time_password() {
        let server = MockServer::start().await;
        mount_private(&server, "Balance").await;
        let venue = Venue::resolve(
            spot(&server.uri()),
            KeyTiers::default(),
            Some(&otp()),
            &stored_own_key("own-key"),
        );
        assert_eq!(venue.source().unwrap(), CredentialSource::Config);
        assert_eq!(
            sent_otp(&venue, &server).await,
            Some(serde_json::json!("123456"))
        );
    }

    #[tokio::test]
    async fn a_login_key_never_sends_the_one_time_password() {
        let server = MockServer::start().await;
        mount_private(&server, "Balance").await;
        let login = CredentialSource::SignIn {
            valid_until: Utc::now() + Duration::days(1),
        };
        let venue = Venue::new(
            spot(&server.uri()),
            Some(credentials(&test_secret(), login)),
            Some(&otp()),
        );
        assert_eq!(sent_otp(&venue, &server).await, None);
    }

    #[test]
    fn a_sessions_malformed_env_key_never_falls_back_to_the_stored_key() {
        let tiers = KeyTiers {
            session: Some(credentials("not base64!", CredentialSource::Env)),
            ..KeyTiers::default()
        };
        let line = Venue::resolve(spot("https://b"), tiers, None, &stored_own_key("own-key"));
        assert!(line.signed_in().is_err());
    }

    // `auth switch` or `auth login` while a tool server runs.
    #[test]
    fn a_refresh_reads_the_stored_key_again() {
        let venue = Venue::resolve(
            spot("https://a"),
            KeyTiers::default(),
            None,
            &stored_own_key("old-key"),
        );
        let refreshed = venue.with_current_stored_key(None, &stored_own_key("new-key"));
        let key = refreshed.key().unwrap();
        assert_eq!(key.api_key.expose_secret(), "new-key");
    }

    #[test]
    fn an_expired_login_key_is_refused_with_the_reason() {
        let expired = CredentialSource::SignIn {
            valid_until: Utc::now() - Duration::minutes(1),
        };
        let venue = Venue::new(
            spot("https://a"),
            Some(credentials(&test_secret(), expired)),
            None,
        );
        let Err(err) = venue.signed_in() else {
            panic!("an expired key must not sign");
        };
        assert_eq!(
            err.to_string(),
            KrakenError::Auth(SIGN_IN_KEY_EXPIRED.into()).to_string()
        );
        assert!(venue.source_in_use().is_none());
        assert!(
            venue.optional_signed_in().is_some(),
            "its mint names the reason"
        );
    }

    fn signer_accepts(secret: &str) -> bool {
        Auth::new(
            SecretString::from("key"),
            &SecretString::from(secret.to_owned()),
        )
        .is_ok()
    }

    /// `setup` and `auth set` save what kraken-auth calls usable; anything the
    /// signer then refused would fail only at the first signed request.
    #[test]
    fn the_signer_accepts_exactly_the_secrets_kraken_auth_calls_usable() {
        for secret in [
            "",
            "c2VjcmV0",
            "c2VjcmV0=",
            "ab-_",
            "not base64 !!",
            " c2VjcmV0",
        ] {
            assert_eq!(
                kraken_auth::is_usable_secret(secret),
                signer_accepts(secret),
                "{secret:?}"
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn the_signer_and_kraken_auth_agree_on_any_secret(
            secret in "[A-Za-z0-9+/=_ -]{0,24}",
        ) {
            proptest::prop_assert_eq!(
                kraken_auth::is_usable_secret(&secret),
                signer_accepts(&secret)
            );
        }

        #[test]
        fn the_signer_and_kraken_auth_agree_on_every_encoded_key(
            key in proptest::collection::vec(proptest::num::u8::ANY, 0..96),
        ) {
            let secret = base64::engine::general_purpose::STANDARD.encode(key);
            proptest::prop_assert!(kraken_auth::is_usable_secret(&secret));
            proptest::prop_assert!(signer_accepts(&secret));
        }
    }

    #[test]
    fn no_credentials_names_the_engines_env_vars() {
        let venue = Venue::new(spot("https://a"), None, None);
        let Err(err) = venue.signed_in() else {
            panic!("no credentials, no account");
        };
        assert!(err.to_string().contains("KRAKEN_API_KEY"), "{err}");
        assert!(err.to_string().contains("kraken auth login"), "{err}");
    }
}
