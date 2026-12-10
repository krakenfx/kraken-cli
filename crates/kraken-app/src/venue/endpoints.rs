//! Where each client connects. `cli.rs` validates every URL; the venues own
//! them. `None` is the production host.

use kraken_core::Endpoint;
use strum::IntoEnumIterator;

/// Production feedback ingest. It takes no signed request, so it is not an API.
pub(crate) const FEEDBACK_URL: &str = "https://cli-feedback.kraken.com/v1/feedback";

/// Every Kraken API URL a client dials when nothing overrides it.
pub(crate) fn production_api_urls() -> impl Iterator<Item = &'static str> {
    [
        kraken_rest::spot::DEFAULT_URL,
        kraken_rest::futures::DEFAULT_URL,
        kraken_ws::futures::DEFAULT_URL,
    ]
    .into_iter()
    .chain(Endpoint::iter().map(Endpoint::default_url))
}

/// Every endpoint a command line resolved.
#[derive(Clone)]
pub(crate) struct Endpoints {
    pub(crate) spot_rest: Option<String>,
    pub(crate) futures_rest: Option<String>,
    pub(crate) streams: StreamEndpoints,
}

/// Kept on the venues: each command opens its own stream clients, where the
/// REST clients are built once.
#[derive(Clone, Default)]
pub(crate) struct StreamEndpoints {
    pub(crate) spot: SpotStreamUrls,
    pub(crate) futures: Option<String>,
}

/// The Spot WS v2 sockets, one per endpoint.
#[derive(Clone, Default)]
pub(crate) struct SpotStreamUrls {
    pub(crate) public: Option<String>,
    pub(crate) auth: Option<String>,
    pub(crate) l3: Option<String>,
}

impl From<SpotStreamUrls> for kraken_ws::Urls {
    fn from(SpotStreamUrls { public, auth, l3 }: SpotStreamUrls) -> Self {
        Self { public, auth, l3 }
    }
}

impl StreamEndpoints {
    pub(crate) fn futures_url(&self) -> &str {
        self.futures
            .as_deref()
            .unwrap_or(kraken_ws::futures::DEFAULT_URL)
    }
}
