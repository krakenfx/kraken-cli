//! Where `auth login` signs in: the sign-in page, the token and key endpoints
//! on the Spot API, and the OAuth client the CLI signs in as.

use super::TlsPolicy;
use crate::{
    config,
    errors::{KrakenError, Result},
    url_policy::{DeferredOverride, Destination},
};
use kraken_auth::{ClientId, Config, Endpoints};
use url::Url;

/// kraken-cli's Kraken Connect client: public, PKCE S256, localhost redirects
/// only. A public client ID is not a secret.
const KRAKEN_CLI_CLIENT_ID: &str = "230dc4f672711a31e0ae01db611cf68c";

/// The sign-in settings. An unset value means production.
#[derive(Clone)]
pub(crate) struct OAuthSettings {
    pub(crate) client_id: Option<String>,
    pub(crate) authorize_url: DeferredOverride,
}

impl OAuthSettings {
    /// Which sign-in page, and where its code goes, given the Spot API that
    /// redeems it. A production code needs verified TLS: it grants the user's
    /// real account.
    pub(super) fn config(&self, spot_api: &str, tls: TlsPolicy) -> Result<Config> {
        let authorize = self
            .authorize_url
            .resolve(Destination::SignIn)
            .map_err(|e| e.labelled(&config::OAUTH_AUTHORIZE_URL.label()))?;
        let authorize = match authorize {
            Some(url) => Url::parse(&url)?,
            None => Endpoints::production().authorize().clone(),
        };
        let endpoints = Endpoints::new(authorize, Url::parse(spot_api)?)?;
        if endpoints.is_production() && tls.accepts_invalid_certs() {
            return Err(KrakenError::Validation(format!(
                "The sign-in to your Kraken account needs verified TLS. Unset {}.",
                config::DANGER_ACCEPT_INVALID_CERTS_ENV
            )));
        }
        let client_id = client_id_for(self.client_id.as_deref(), &endpoints)?;
        Ok(Config::new(client_id).with_endpoints(endpoints))
    }
}

/// The built-in client is registered on the production sign-in page only, so
/// another page needs its own client ID rather than a confusing remote refusal.
fn client_id_for(client_id: Option<&str>, endpoints: &Endpoints) -> Result<ClientId> {
    match client_id {
        Some(id) => Ok(id.parse()?),
        None if endpoints.is_production() => Ok(KRAKEN_CLI_CLIENT_ID.parse()?),
        None => Err(KrakenError::Config(format!(
            "A sign-in page override ({}) needs its own client ID: set {}.",
            config::OAUTH_AUTHORIZE_URL.env,
            config::OAUTH_CLIENT_ID_ENV
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign_in_page(authorize: &str) -> Endpoints {
        Endpoints::new(
            Url::parse(authorize).unwrap(),
            Url::parse("https://api.kraken.com").unwrap(),
        )
        .unwrap()
    }

    /// The client Kraken Connect registered for production; no e2e run signs in
    /// for real, so this is the only check that catches a swapped id.
    #[test]
    fn production_sign_in_uses_the_registered_client() {
        let id = client_id_for(None, &Endpoints::production()).unwrap();
        assert_eq!(id.as_str(), "230dc4f672711a31e0ae01db611cf68c");
    }

    #[test]
    fn an_explicit_client_id_wins_over_the_registered_one() {
        let id = client_id_for(Some("abc123"), &Endpoints::production()).unwrap();
        assert_eq!(id.as_str(), "abc123");
    }

    #[test]
    fn another_sign_in_page_never_gets_the_production_client() {
        let page = sign_in_page("https://sign-in.example/oauth/authorize");
        let refused = client_id_for(None, &page).unwrap_err();
        assert!(matches!(refused, KrakenError::Config(_)), "{refused}");
    }
}
