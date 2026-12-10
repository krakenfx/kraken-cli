//! The feed client: one self-reconnecting connection per feed, shut down when
//! its handle drops.

use super::{ChallengeSigner, FeedEvent, FeedName, connection::FeedConnection};
use crate::{
    ReconnectPolicy,
    config::header_names,
    transport::{Transport, TungsteniteTransport},
};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_util::sync::{CancellationToken, DropGuard};

/// A feed and what subscribing to it takes.
pub enum Subscription {
    /// Market data for `products`.
    Public {
        feed: FeedName,
        products: Vec<String>,
    },
    /// An account feed, subscribed with a challenge `signer` signs.
    Private {
        feed: FeedName,
        signer: Arc<dyn ChallengeSigner>,
    },
}

impl Subscription {
    pub fn feed(&self) -> FeedName {
        match self {
            Self::Public { feed, .. } | Self::Private { feed, .. } => *feed,
        }
    }
}

/// Hand-written: the signer holds a credential.
impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Public { feed, products } => f
                .debug_struct("Public")
                .field("feed", feed)
                .field("products", products)
                .finish(),
            Self::Private { feed, .. } => f
                .debug_struct("Private")
                .field("feed", feed)
                .finish_non_exhaustive(),
        }
    }
}

/// Where a feed connects.
#[derive(Clone)]
pub struct FeedConfig {
    pub url: String,
    /// Disables TLS verification (`--danger-accept-invalid-certs`), for test
    /// hosts only.
    pub accept_invalid_certs: bool,
    /// Handshake headers, injected by the application.
    pub headers: Vec<(String, String)>,
}

/// Hand-written: header values carry instance identity, names suffice.
impl std::fmt::Debug for FeedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedConfig")
            .field("url", &"<configured>")
            .field("accept_invalid_certs", &self.accept_invalid_certs)
            .field("headers", &header_names(&self.headers))
            .finish()
    }
}

/// A handle to one feed's connection. Dropping it closes the socket; the
/// events flow through the separate [`FeedEvents`].
#[must_use = "dropping the FeedClient handle closes the feed"]
#[derive(Debug)]
pub struct FeedClient {
    _guard: DropGuard,
}

/// A feed's events, buffered from the moment its connection spawns. Dropping
/// it winds the connection down.
pub type FeedEvents = UnboundedReceiverStream<FeedEvent>;

impl FeedClient {
    /// Every failure, the first dial's included, arrives as a [`FeedEvent`]: a
    /// dial is retried before the feed gives up.
    pub fn connect(
        subscription: Subscription,
        config: &FeedConfig,
        policy: ReconnectPolicy,
    ) -> (Self, FeedEvents) {
        let transport = TungsteniteTransport::new(
            config.url.clone(),
            config.accept_invalid_certs,
            config.headers.clone(),
        );
        let (client, events, connection) = Self::detached(transport, subscription, policy);
        tokio::spawn(connection.run());
        (client, events)
    }

    /// The handle, its events and the connection that feeds them, not yet
    /// running: only a concrete transport's connection is provably `Send`
    /// to spawn.
    pub(super) fn detached<T: Transport>(
        transport: T,
        subscription: Subscription,
        policy: ReconnectPolicy,
    ) -> (Self, FeedEvents, FeedConnection<T>) {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let shutdown = CancellationToken::new();
        let connection = FeedConnection {
            transport,
            subscription,
            policy,
            events_tx,
            shutdown: shutdown.child_token(),
        };
        let client = Self {
            _guard: shutdown.drop_guard(),
        };
        (client, FeedEvents::new(events_rx), connection)
    }
}
