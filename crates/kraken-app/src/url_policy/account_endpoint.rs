//! Whose account a client's signed requests reach, judged by the host policy
//! that vets every override.

use super::{Destination, without_userinfo};
use std::fmt;
use url::Url;

/// Where a client's signed requests land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AccountEndpoint {
    /// A host Kraken's production APIs serve.
    Kraken,
    /// Any other host an override named. A fake venue, a test environment and
    /// a proxy look alike from here, so none is called Kraken's.
    Custom(CustomHost),
}

/// A non-production base URL's host; never its userinfo, path or query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CustomHost(String);

impl fmt::Display for CustomHost {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AccountEndpoint {
    /// Matched by host alone, so a port or path on a production host is still
    /// Kraken's. A URL without a host is not.
    pub(crate) fn at(base_url: &str) -> Self {
        // Defensive arms: a vetted override and every production URL name a host.
        let url = match Url::parse(base_url) {
            Ok(url) => url,
            // `without_userinfo` redacts what it cannot parse.
            Err(_) => return Self::Custom(CustomHost(without_userinfo(base_url))),
        };
        match url.host_str() {
            Some(host) if Destination::Api.trusts(host) => Self::Kraken,
            Some(host) => Self::Custom(CustomHost(host.to_owned())),
            // An opaque path can hold a `user:pass@` no parser strips.
            None => Self::Custom(CustomHost(format!("{}:", url.scheme()))),
        }
    }

    pub(crate) fn custom_host(&self) -> Option<&CustomHost> {
        match self {
            Self::Kraken => None,
            Self::Custom(host) => Some(host),
        }
    }
}

/// The words every notice and prompt uses for the account. A custom host may
/// proxy to Kraken, so its phrase still warns of real money.
impl fmt::Display for AccountEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Kraken => f.write_str("the real Kraken account"),
            Self::Custom(host) => {
                write!(
                    f,
                    "the account at {host} (custom endpoint; may be real money)"
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::venue;

    fn custom_host(base_url: &str) -> Option<String> {
        AccountEndpoint::at(base_url)
            .custom_host()
            .map(ToString::to_string)
    }

    /// Every host an API override may name is Kraken's account, not only the
    /// host of the client it replaces.
    #[test]
    fn every_trusted_api_host_is_kraken_s_account() {
        for url in venue::production_api_urls() {
            assert_eq!(AccountEndpoint::at(url), AccountEndpoint::Kraken, "{url}");
        }
    }

    #[test]
    fn a_port_path_or_case_on_a_production_host_is_still_kraken() {
        for url in [
            "https://API.kraken.com/",
            "https://api.kraken.com:443/0/private",
        ] {
            assert_eq!(AccountEndpoint::at(url), AccountEndpoint::Kraken, "{url}");
        }
    }

    #[test]
    fn another_host_is_custom_and_named_without_its_userinfo() {
        assert_eq!(
            custom_host("https://user:pass@127.0.0.1:18443/x").as_deref(),
            Some("127.0.0.1")
        );
    }

    /// A lookalike that merely contains a production host is not it.
    #[test]
    fn a_suffix_of_a_production_host_is_custom() {
        assert_eq!(
            custom_host("https://api.kraken.com.example.net").as_deref(),
            Some("api.kraken.com.example.net")
        );
    }

    /// An opaque path can carry a `user:pass@` that `without_userinfo` cannot
    /// strip, so only the scheme is named.
    #[test]
    fn a_url_without_a_host_is_named_by_its_scheme_alone() {
        assert_eq!(
            custom_host("mailto:trader:hunter2@x").as_deref(),
            Some("mailto:")
        );
    }

    /// An unparseable URL cannot be stripped of its userinfo, so its text is
    /// never echoed.
    #[test]
    fn an_unparseable_url_is_custom_and_never_echoes_a_password() {
        let host = custom_host("https://trader:hunter2@").unwrap();
        assert!(!host.contains("hunter2"), "{host}");
    }
}
