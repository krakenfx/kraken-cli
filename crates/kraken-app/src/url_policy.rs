//! Which URLs an override may point at: secure schemes only, no embedded
//! credentials, and the production hosts of what it replaces unless the user
//! opts out.

use crate::{
    config::DANGER_ALLOW_ANY_URL_HOST_ENV,
    errors::{KrakenError, Result},
    venue,
};
use url::Url;

mod account_endpoint;
pub(crate) use account_endpoint::AccountEndpoint;

/// The URL for a message or a log line. Its userinfo can hold a password.
pub(crate) fn without_userinfo(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut parsed) => {
            // Both fail only on a URL that cannot carry userinfo, so none is left.
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.to_string()
        }
        Err(_) => "<invalid URL>".to_string(),
    }
}

/// What an override replaces. Each trusts only the hosts of its own production
/// URLs, so a signed request never reaches the sign-in page or the feedback
/// ingest.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Destination {
    /// Kraken's REST and WebSocket APIs.
    Api,
    /// The sign-in page `auth login` opens.
    SignIn,
    /// The feedback ingest.
    Feedback,
}

impl Destination {
    fn trusts(self, host: &str) -> bool {
        match self {
            Self::Api => venue::production_api_urls().any(|url| has_host(url, host)),
            Self::SignIn => {
                kraken_auth::Endpoints::production().authorize().host_str() == Some(host)
            }
            Self::Feedback => has_host(venue::FEEDBACK_URL, host),
        }
    }

    /// A local http mock may stand in for the feedback ingest, which receives
    /// no credential.
    fn admits_plain_http(self, hosts: HostPolicy) -> bool {
        matches!((self, hosts), (Self::Feedback, HostPolicy::AnyHost))
    }
}

/// Which hosts an override may name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostPolicy {
    /// The production hosts of what the override replaces.
    KrakenOnly,
    /// `--danger-allow-any-url-host`: test and self-hosted environments.
    AnyHost,
}

/// An override checked only when the one command that dials it runs, so a bad
/// value breaks that command alone. No `Debug`: the raw value may hold a
/// password.
#[derive(Clone)]
pub(crate) struct DeferredOverride {
    raw: Option<String>,
    hosts: HostPolicy,
}

impl DeferredOverride {
    pub(crate) fn new(raw: Option<String>, hosts: HostPolicy) -> Self {
        Self { raw, hosts }
    }

    /// The value as given, unchecked, for a REPL line to inherit.
    pub(crate) fn raw(&self) -> Option<&str> {
        self.raw.as_deref()
    }

    /// The checked override; `None` leaves the client on its production URL.
    pub(crate) fn resolve(&self, destination: Destination) -> Result<Option<String>> {
        resolve_override(self.raw(), self.hosts, destination)
    }
}

/// An unparseable production URL trusts nothing, so the policy fails closed.
fn has_host(url: &str, host: &str) -> bool {
    Url::parse(url).is_ok_and(|url| url.host_str() == Some(host))
}

/// Only `https` and `wss`, unless `plain_http` admits `http`. Error messages
/// redact any embedded credentials from the URL authority.
fn parse(url: &str, plain_http: bool) -> Result<Url> {
    let parsed = Url::parse(url)
        .map_err(|_| KrakenError::Validation(format!("Invalid URL: {}", without_userinfo(url))))?;
    match parsed.scheme() {
        "https" | "wss" => Ok(parsed),
        "http" if plain_http => Ok(parsed),
        scheme @ ("http" | "ws") => Err(KrakenError::Validation(format!(
            "Insecure URL scheme '{}' rejected for {}. Only https:// and wss:// are allowed.",
            scheme,
            without_userinfo(url)
        ))),
        scheme => Err(KrakenError::Validation(format!(
            "Unsupported URL scheme '{}'. Only https:// and wss:// are allowed.",
            scheme
        ))),
    }
}

/// The one host check: every scheme `parse` admits is special, and the url
/// crate refuses a special URL without a host, so this guards its contract.
fn host_of(parsed: &Url) -> Result<&str> {
    parsed
        .host_str()
        .ok_or_else(|| KrakenError::Validation("URL must include a host".to_string()))
}

/// [`HostPolicy::AnyHost`] relaxes the host check, never the credential check.
pub(crate) fn resolve_override(
    value: Option<&str>,
    hosts: HostPolicy,
    destination: Destination,
) -> Result<Option<String>> {
    let Some(url) = value else {
        return Ok(None);
    };
    let parsed = parse(url, destination.admits_plain_http(hosts))?;
    let host = host_of(&parsed)?;
    let trusted = destination.trusts(host);
    if !trusted && hosts == HostPolicy::KrakenOnly {
        return Err(KrakenError::Validation(format!(
            "Untrusted URL host '{host}'. Allowed hosts are production Kraken endpoints. To \
             override this check, set {DANGER_ALLOW_ANY_URL_HOST_ENV}=1."
        )));
    }
    // A password in the URL would reach logs and an `Authorization` header.
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(KrakenError::Validation(format!(
            "Credentials in URL rejected for {}. Remove the user name and password.",
            without_userinfo(url)
        )));
    }
    if !trusted {
        tracing::warn!(
            %host,
            "using non-Kraken URL host because {DANGER_ALLOW_ANY_URL_HOST_ENV} is enabled"
        );
    }
    if parsed.scheme() == "http" {
        tracing::warn!(
            %url,
            "using insecure http because {DANGER_ALLOW_ANY_URL_HOST_ENV} is enabled"
        );
    }
    Ok(Some(url.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any host, so only the scheme and shape checks can refuse.
    fn checked(url: &str) -> Result<Option<String>> {
        resolve_override(Some(url), HostPolicy::AnyHost, Destination::Api)
    }

    #[test]
    fn an_override_rejects_ws() {
        let err = checked("ws://ws.kraken.com/v2").unwrap_err();
        assert!(err.to_string().contains("Insecure"));
    }

    #[test]
    fn an_override_rejects_ftp() {
        let err = checked("ftp://api.kraken.com").unwrap_err();
        assert!(err.to_string().contains("Unsupported"));
    }

    #[test]
    fn an_override_rejects_nonsense() {
        let err = checked("not-a-url").unwrap_err();
        assert!(err.to_string().contains("Invalid URL"), "{err}");
    }

    #[test]
    fn an_override_rejects_a_scheme_without_a_host() {
        assert!(checked("https://").is_err());
    }

    #[test]
    fn a_scheme_refusal_redacts_credentials() {
        let err = checked("http://user:pass@api.kraken.com").unwrap_err();
        let msg = err.to_string();
        assert!(
            !msg.contains("user:pass"),
            "Credentials leaked in error: {msg}"
        );
        assert!(msg.contains("Insecure"));
    }

    #[test]
    fn every_production_url_passes_its_own_policy() {
        let production = venue::production_api_urls()
            .map(|url| (url.to_string(), Destination::Api))
            .chain([
                (
                    kraken_auth::Endpoints::production().authorize().to_string(),
                    Destination::SignIn,
                ),
                (venue::FEEDBACK_URL.to_string(), Destination::Feedback),
            ]);
        for (url, destination) in production {
            let resolved = resolve_override(Some(&url), HostPolicy::KrakenOnly, destination)
                .unwrap_or_else(|err| panic!("{url}: {err}"));
            assert_eq!(resolved.as_deref(), Some(url.as_str()));
        }
    }

    #[test]
    fn a_url_with_userinfo_is_refused_without_echoing_it() {
        let err = resolve_override(
            Some("https://trader:hunter2@api.kraken.com"),
            HostPolicy::KrakenOnly,
            Destination::Api,
        )
        .unwrap_err();
        assert!(matches!(err, KrakenError::Validation(_)), "{err:?}");
        assert!(!err.to_string().contains("hunter2"), "{err}");
    }

    #[test]
    fn the_sign_in_host_is_not_trusted_for_signed_requests() {
        assert!(
            resolve_override(
                Some("https://www.kraken.com"),
                HostPolicy::KrakenOnly,
                Destination::Api
            )
            .is_err()
        );
        assert!(
            resolve_override(
                Some("https://www.kraken.com/oauth/authorize"),
                HostPolicy::KrakenOnly,
                Destination::SignIn
            )
            .is_ok()
        );
        assert!(
            resolve_override(
                Some("https://api.kraken.com/oauth/authorize"),
                HostPolicy::KrakenOnly,
                Destination::SignIn
            )
            .is_err()
        );
    }

    #[test]
    fn the_feedback_endpoint_trusts_only_the_feedback_host() {
        let result = resolve_override(
            Some("https://api.kraken.com/v1/feedback"),
            HostPolicy::KrakenOnly,
            Destination::Feedback,
        );
        assert!(result.is_err());
    }

    #[test]
    fn resolve_override_none_when_absent() {
        let result = resolve_override(None, HostPolicy::KrakenOnly, Destination::Api).unwrap();
        assert_eq!(result, None);
    }

    #[test]
    fn resolve_override_rejects_insecure_scheme() {
        let err = resolve_override(
            Some("http://api.kraken.com"),
            HostPolicy::KrakenOnly,
            Destination::Api,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Insecure"));
    }

    #[test]
    fn resolve_override_rejects_untrusted_host_by_default() {
        let err = resolve_override(
            Some("https://evil.example.com"),
            HostPolicy::KrakenOnly,
            Destination::Api,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Untrusted URL host"));
    }

    #[test]
    fn resolve_override_allows_untrusted_host_when_opted_in() {
        let result = resolve_override(
            Some("https://evil.example.com"),
            HostPolicy::AnyHost,
            Destination::Api,
        )
        .unwrap();
        assert_eq!(result, Some("https://evil.example.com".to_string()));
    }
}
