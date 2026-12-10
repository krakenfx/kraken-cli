//! The one place clients are built: one REST pool for both venues, one TLS
//! policy, one client identity, and the command's attribution on every request.
//! The WS, sign-in and feedback clients are handed out ready from here too.

use super::{
    Endpoints, FEEDBACK_URL, Venue,
    feedback::FeedbackIngest,
    futures_ws::{FeedRequest, FuturesChallengeSigner},
    oauth::OAuthSettings,
    ws_token::SpotTokenSource,
};
use crate::{
    errors::Result,
    telemetry::ClientIdentity,
    url_policy::{AccountEndpoint, DeferredOverride, Destination, HostPolicy},
};
use kraken_attribution::Attribution;
use kraken_auth::{AuthClient, KeyTiers, StoredKeys};
use kraken_contract::{futures_ws::FuturesWsCommand, tool::Credentials};
use kraken_core::WsSubscription;
use kraken_rest::{ClientOptions, Identity, Tls, Transport, futures::FuturesRest, spot::SpotRest};
use kraken_ws::{
    EventStream, ReconnectPolicy, RequestClient, StreamClient, WsConfig,
    futures::{FeedClient, FeedConfig, FeedEvents, Subscription},
};
use secrecy::SecretString;
use std::{num::NonZeroU64, sync::Arc, time::Duration};

/// Everything one context asks of its venues, already resolved: URLs
/// validated, and a REPL line's session settings folded in by `cli.rs`. The
/// sign-in page and the feedback ingest are checked when their command runs.
pub(crate) struct VenueConfig {
    pub(crate) tls: TlsPolicy,
    pub(crate) hosts: HostPolicy,
    pub(crate) endpoints: Endpoints,
    pub(crate) oauth: OAuthSettings,
    pub(crate) feedback: DeferredOverride,
    pub(crate) spot_key: KeyTiers,
    pub(crate) futures_key: KeyTiers,
    pub(crate) otp: Option<SecretString>,
    pub(crate) consent: AttributionConsent,
    /// `--ws-reconnect-base-ms`: the first reconnect delay of every WS client,
    /// from which its schedule escalates. `None` keeps each protocol's own.
    pub(crate) reconnect_base: Option<Duration>,
}

/// Whether every client (REST, WS, sign-in, feedback) verifies the server's
/// certificate.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TlsPolicy {
    Verified,
    /// `--danger-accept-invalid-certs`: for local fake venues with self-signed
    /// certificates only.
    DangerAcceptInvalidCerts,
}

impl TlsPolicy {
    pub(crate) fn accepts_invalid_certs(self) -> bool {
        match self {
            Self::Verified => false,
            Self::DangerAcceptInvalidCerts => true,
        }
    }
}

impl From<TlsPolicy> for Tls {
    fn from(policy: TlsPolicy) -> Self {
        match policy {
            TlsPolicy::Verified => Self::Verified,
            TlsPolicy::DangerAcceptInvalidCerts => Self::DangerAcceptInvalidCerts,
        }
    }
}

/// Whether requests may name the command behind them: `--no-attribution` /
/// `KRAKEN_NO_ATTRIBUTION` withholds it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttributionConsent {
    Granted,
    OptedOut,
}

/// What a context's requests say about the command behind them.
#[derive(Clone)]
pub(crate) enum RequestAttribution {
    /// `--no-attribution` / `KRAKEN_NO_ATTRIBUTION`: nothing, for the session.
    OptedOut,
    /// Nothing: no command admitted, or its headers would not encode.
    Unadmitted,
    /// The admitted command, for clients built outside the venues' transport.
    Admitted(Attribution),
}

impl RequestAttribution {
    pub(crate) fn is_opted_out(&self) -> bool {
        matches!(self, Self::OptedOut)
    }

    pub(crate) fn admitted(&self) -> Option<&Attribution> {
        match self {
            Self::Admitted(attribution) => Some(attribution),
            Self::OptedOut | Self::Unadmitted => None,
        }
    }
}

/// Every client a command reaches. A long-lived MCP server or shell keeps one,
/// and so its keep-alive connections, across commands.
#[derive(Clone)]
pub(crate) struct Venues {
    /// With no attribution: every attributed handle derives from it, so a REPL
    /// line never inherits a command's.
    pool: Transport,
    identity: ClientIdentity,
    tls: TlsPolicy,
    /// Kept so a REPL line checks what it types as its session did.
    hosts: HostPolicy,
    endpoints: Endpoints,
    oauth: OAuthSettings,
    feedback: DeferredOverride,
    spot: Venue<SpotRest>,
    futures: Venue<FuturesRest>,
    /// Kept beside the venues so that a key stored after startup still gets it.
    otp: Option<SecretString>,
    attribution: RequestAttribution,
    reconnect_base: Option<Duration>,
}

/// Which attribution a WS handshake carries: a socket that authenticates acts
/// on the real account, as a signed REST request does.
#[derive(Clone, Copy)]
enum WsAccess {
    Public,
    Signed,
}

/// A private feed's challenge is signed with the key, so its socket acts on
/// the real account.
impl From<&Subscription> for WsAccess {
    fn from(subscription: &Subscription) -> Self {
        match subscription {
            Subscription::Public { .. } => Self::Public,
            Subscription::Private { .. } => Self::Signed,
        }
    }
}

impl Venues {
    /// `config`'s venues on a new connection pool. `stored` is read only when
    /// no flag, env or session key wins.
    pub(crate) fn resolve(
        config: VenueConfig,
        identity: ClientIdentity,
        stored: &StoredKeys,
    ) -> Result<Self> {
        let pool = Transport::new(&rest_options(config.tls, &identity))?;
        Ok(Self::on_pool(pool, identity, config, stored))
    }

    /// `config`'s venues on this pool when the TLS policy is the same, so a
    /// REPL line keeps its session's keep-alive connections.
    pub(crate) fn reconfigured(&self, config: VenueConfig, stored: &StoredKeys) -> Result<Self> {
        if config.tls == self.tls {
            Ok(Self::on_pool(
                self.pool.clone(),
                self.identity.clone(),
                config,
                stored,
            ))
        } else {
            Self::resolve(config, self.identity.clone(), stored)
        }
    }

    fn on_pool(
        pool: Transport,
        identity: ClientIdentity,
        config: VenueConfig,
        stored: &StoredKeys,
    ) -> Self {
        let VenueConfig {
            tls,
            hosts,
            endpoints,
            oauth,
            feedback,
            spot_key,
            futures_key,
            otp,
            consent,
            reconnect_base,
        } = config;
        let spot = Venue::resolve(
            SpotRest::new(pool.clone(), endpoints.spot_rest.clone()),
            spot_key,
            otp.as_ref(),
            stored,
        );
        let futures = Venue::resolve(
            FuturesRest::new(pool.clone(), endpoints.futures_rest.clone()),
            futures_key,
            otp.as_ref(),
            stored,
        );
        let attribution = match consent {
            AttributionConsent::OptedOut => RequestAttribution::OptedOut,
            AttributionConsent::Granted => RequestAttribution::Unadmitted,
        };
        Self {
            pool,
            identity,
            tls,
            hosts,
            endpoints,
            oauth,
            feedback,
            spot,
            futures,
            otp,
            attribution,
            reconnect_base,
        }
    }

    /// The same pool, carrying `attribution`'s headers. Opted-out venues stay
    /// as they are. Headers that will not encode leave them unattributed:
    /// attribution never costs a command.
    pub(crate) fn attributed(&self, attribution: Attribution) -> Self {
        if self.attribution.is_opted_out() {
            return self.clone();
        }
        let (public, signing, attribution) = match self.handles(&attribution) {
            Ok((public, signing)) => (public, signing, RequestAttribution::Admitted(attribution)),
            Err(error) => {
                tracing::warn!(%error, "requests go unattributed");
                (
                    self.pool.clone(),
                    self.pool.clone(),
                    RequestAttribution::Unadmitted,
                )
            }
        };
        Self {
            spot: self.spot.on_transports(&public, &signing),
            futures: self.futures.on_transports(&public, &signing),
            attribution,
            ..self.clone()
        }
    }

    fn handles(&self, attribution: &Attribution) -> Result<(Transport, Transport)> {
        let public = self.pool.with_headers(attribution.public_headers())?;
        let signing = self.pool.with_headers(attribution.signed_headers())?;
        Ok((public, signing))
    }

    /// These venues with the stored keys read again. Flag and env keys stay,
    /// and so do the clients.
    pub(crate) fn with_current_stored_keys(&self, stored: &StoredKeys) -> Self {
        Self {
            spot: self.spot.with_current_stored_key(self.otp.as_ref(), stored),
            futures: self
                .futures
                .with_current_stored_key(self.otp.as_ref(), stored),
            ..self.clone()
        }
    }

    pub(crate) fn spot(&self) -> &Venue<SpotRest> {
        &self.spot
    }

    pub(crate) fn futures(&self) -> &Venue<FuturesRest> {
        &self.futures
    }

    /// The account a call signing with `credentials` reaches. The Spot host
    /// also mints the token every Spot WS trading call carries.
    pub(crate) fn account_endpoint(&self, credentials: Credentials) -> AccountEndpoint {
        match credentials {
            Credentials::Futures => AccountEndpoint::at(self.futures.rest().base_url()),
            Credentials::None | Credentials::Spot | Credentials::SpotWhenLive => {
                self.spot_account()
            }
        }
    }

    /// The account every live workspace allocates.
    pub(crate) fn spot_account(&self) -> AccountEndpoint {
        AccountEndpoint::at(self.spot.rest().base_url())
    }

    /// The error a call signing with `credentials` would give, before anything
    /// is asked or sent.
    pub(crate) fn ensure_signed_in(&self, credentials: Credentials) -> Result<()> {
        match credentials {
            // Only the leaf learns whether its account is live; its signed call
            // refuses a missing key then.
            Credentials::None | Credentials::SpotWhenLive => Ok(()),
            Credentials::Spot => self.spot.ensure_signed_in(),
            Credentials::Futures => self.futures.ensure_signed_in(),
        }
    }

    pub(crate) fn tls(&self) -> TlsPolicy {
        self.tls
    }

    pub(crate) fn host_policy(&self) -> HostPolicy {
        self.hosts
    }

    pub(crate) fn endpoints(&self) -> &Endpoints {
        &self.endpoints
    }

    pub(crate) fn oauth(&self) -> &OAuthSettings {
        &self.oauth
    }

    pub(crate) fn feedback_endpoint(&self) -> &DeferredOverride {
        &self.feedback
    }

    /// The browser sign-in's client, or why its settings are refused: checked
    /// here, so a bad override breaks only `auth login`. Its codes are redeemed
    /// at the Spot API.
    pub(crate) fn login_client(&self) -> Result<AuthClient> {
        let config = self.oauth.config(self.spot.rest().base_url(), self.tls)?;
        let http = Transport::sign_in_http(&self.unpooled_options())?;
        Ok(AuthClient::new(config, http))
    }

    /// The feedback ingest, or why its endpoint override is refused: checked
    /// here, so a bad one breaks only `feedback`.
    pub(crate) fn feedback(&self) -> Result<FeedbackIngest> {
        let endpoint = self
            .feedback
            .resolve(Destination::Feedback)?
            .unwrap_or_else(|| FEEDBACK_URL.to_owned());
        FeedbackIngest::new(endpoint, &self.unpooled_options())
    }

    pub(crate) fn otp(&self) -> Option<&SecretString> {
        self.otp.as_ref()
    }

    pub(crate) fn reconnect_base(&self) -> Option<Duration> {
        self.reconnect_base
    }

    /// The Spot streams for `subs`, connected. Returns the WS layer's error,
    /// so a rejected token mint can name the channels it refused.
    pub(crate) async fn spot_stream(
        &self,
        subs: Vec<WsSubscription>,
        req_id: Option<NonZeroU64>,
    ) -> kraken_core::error::Result<(StreamClient, EventStream)> {
        let policy = self.reconnect_policy(ReconnectPolicy::default());
        StreamClient::connect(subs, req_id, &self.spot_ws_config(), policy).await
    }

    /// The Spot one-shot request client: each send opens its own socket.
    pub(crate) fn spot_requests(&self) -> RequestClient {
        RequestClient::new(self.spot_ws_config())
    }

    /// The feed `command` streams, connecting; a private feed subscribes with
    /// the futures key, so a missing key fails here.
    pub(crate) fn futures_feed(
        &self,
        command: &FuturesWsCommand,
    ) -> Result<(FeedClient, FeedEvents)> {
        let (subscription, config) = self.futures_feed_plan(command)?;
        let policy = self.reconnect_policy(kraken_ws::futures::RECONNECT_POLICY);
        Ok(FeedClient::connect(subscription, &config, policy))
    }

    fn futures_feed_plan(&self, command: &FuturesWsCommand) -> Result<(Subscription, FeedConfig)> {
        let subscription = match FeedRequest::from(command) {
            FeedRequest::Public { feed, products } => Subscription::Public {
                feed,
                products: products.to_vec(),
            },
            FeedRequest::Private { feed } => {
                let account = self.futures.signed_in()?.clone();
                let signer = Arc::new(FuturesChallengeSigner(account));
                Subscription::Private { feed, signer }
            }
        };
        let config = FeedConfig {
            url: self.endpoints.streams.futures_url().to_owned(),
            accept_invalid_certs: self.tls.accepts_invalid_certs(),
            headers: self.ws_handshake_headers(WsAccess::from(&subscription)),
        };
        Ok((subscription, config))
    }

    /// The token source is `None` without Spot credentials: private endpoints
    /// then fail closed inside the client.
    fn spot_ws_config(&self) -> WsConfig {
        WsConfig {
            urls: self.endpoints.streams.spot.clone().into(),
            accept_invalid_certs: self.tls.accepts_invalid_certs(),
            token_source: self.ws_token_source(),
            // The transport crate takes the identity headers as data; it knows
            // nothing about this binary's identity.
            public_headers: self.ws_handshake_headers(WsAccess::Public),
            auth_headers: self.ws_handshake_headers(WsAccess::Signed),
        }
    }

    /// `schedule` starting from `--ws-reconnect-base-ms` when it is set.
    fn reconnect_policy(&self, schedule: ReconnectPolicy) -> ReconnectPolicy {
        match self.reconnect_base {
            Some(initial) => ReconnectPolicy {
                initial,
                ..schedule
            },
            None => schedule,
        }
    }

    fn ws_token_source(&self) -> Option<Arc<dyn kraken_ws::TokenSource>> {
        let account = self.spot.optional_signed_in()?;
        Some(Arc::new(SpotTokenSource::new(account)))
    }

    pub(crate) fn attribution(&self) -> &RequestAttribution {
        &self.attribution
    }

    /// The admitted command's headers, for a client built outside the pool.
    pub(crate) fn attribution_headers(&self) -> Vec<(String, String)> {
        self.attribution
            .admitted()
            .map(Attribution::public_headers)
            .unwrap_or_default()
    }

    /// The pool's options plus the admitted command's headers, for a client the
    /// pool cannot serve: the sign-in follows no redirect, and the feedback
    /// upload times out sooner.
    fn unpooled_options(&self) -> ClientOptions {
        let mut options = rest_options(self.tls, &self.identity);
        options.identity.headers.extend(self.attribution_headers());
        options
    }

    fn ws_handshake_headers(&self, access: WsAccess) -> Vec<(String, String)> {
        let attribution = self.attribution.admitted().map(|attribution| match access {
            WsAccess::Public => attribution.public_headers(),
            WsAccess::Signed => attribution.signed_headers(),
        });
        self.identity
            .ws_handshake_headers()
            .into_iter()
            .chain(attribution.into_iter().flatten())
            .collect()
    }
}

/// The transport inputs both REST venues share.
fn rest_options(tls: TlsPolicy, identity: &ClientIdentity) -> ClientOptions {
    ClientOptions {
        tls: tls.into(),
        identity: Identity {
            user_agent: identity.user_agent(),
            headers: identity.rest_headers(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{parse, test_key, venue_config, venues};
    use kraken_attribution::{FrontEnd, InvocationId, Mode};
    use kraken_contract::{command::Command, futures::FuturesCommand};

    const MODE: &str = "X-Kraken-Mode";

    /// `argv`'s venues, its requests acting on a paper account.
    fn acting_on_paper(argv: &[&str]) -> Venues {
        let attribution = Attribution::new(
            parse(argv).classification(),
            FrontEnd::Cli,
            InvocationId::from(uuid::Uuid::new_v4()),
        )
        .acting_on(Mode::Paper);
        venues(venue_config(None, Some(test_key("test-api-key")))).attributed(attribution)
    }

    fn mode(headers: &[(String, String)]) -> Option<&str> {
        headers
            .iter()
            .find(|(name, _)| name == MODE)
            .map(|(_, value)| value.as_str())
    }

    fn futures_ws(argv: &[&str]) -> FuturesWsCommand {
        match parse(argv) {
            Command::Futures(FuturesCommand::Ws(command)) => command,
            _ => panic!("{argv:?} is not a futures ws command"),
        }
    }

    fn feed_headers(argv: &[&str]) -> Vec<(String, String)> {
        let venues = acting_on_paper(argv);
        let (_, config) = venues.futures_feed_plan(&futures_ws(argv)).unwrap();
        config.headers
    }

    #[test]
    fn every_ws_handshake_carries_the_identity_and_the_command() {
        let config = acting_on_paper(&["ws", "ticker", "BTC/USD"]).spot_ws_config();
        let command = ("X-Kraken-Command".to_owned(), "kraken_ws_ticker".to_owned());
        let origin = ("x-korigin".to_owned(), "u004".to_owned());
        for headers in [&config.public_headers, &config.auth_headers] {
            assert!(headers.contains(&command), "{headers:?}");
            assert!(headers.contains(&origin), "{headers:?}");
        }
    }

    // A handshake that authenticates reaches the real account.
    #[test]
    fn an_authenticated_spot_socket_carries_the_signed_attribution() {
        let config = acting_on_paper(&["ws", "executions"]).spot_ws_config();
        assert_eq!(mode(&config.auth_headers), Some("live"));
        assert_eq!(mode(&config.public_headers), Some("paper"));
    }

    #[test]
    fn a_private_futures_feed_carries_the_signed_attribution() {
        assert_eq!(
            mode(&feed_headers(&["futures", "ws", "fills"])),
            Some("live")
        );
    }

    #[test]
    fn a_public_futures_feed_carries_the_public_attribution() {
        let headers = feed_headers(&["futures", "ws", "ticker", "PF_XBTUSD"]);
        assert_eq!(mode(&headers), Some("paper"));
    }
}
