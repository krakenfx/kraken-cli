//! The Futures v1 wire: the requests this client sends and the frames it reads,
//! per <https://docs.kraken.com/api/docs/guides/futures-websockets>.

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use std::sync::Arc;

/// A feed, by its wire name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedName {
    Ticker,
    Trade,
    Book,
    Fills,
    OpenOrders,
    OpenPositions,
    AccountBalancesAndMargins,
    NotificationsAuth,
    AccountLog,
}

impl FeedName {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Ticker => "ticker",
            Self::Trade => "trade",
            Self::Book => "book",
            Self::Fills => "fills",
            Self::OpenOrders => "open_orders",
            Self::OpenPositions => "open_positions",
            Self::AccountBalancesAndMargins => "account_balances_and_margins",
            Self::NotificationsAuth => "notifications_auth",
            Self::AccountLog => "account_log",
        }
    }
}

impl std::fmt::Display for FeedName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.wire_name())
    }
}

impl Serialize for FeedName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.wire_name())
    }
}

/// One request frame, named by its `event`.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(super) enum Request<'a> {
    Challenge { api_key: &'a str },
    Subscribe(Subscribe<'a>),
    Ping,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Subscribe<'a> {
    Public {
        feed: FeedName,
        #[serde(skip_serializing_if = "<[String]>::is_empty")]
        product_ids: &'a [String],
    },
    Private {
        feed: FeedName,
        api_key: &'a str,
        original_challenge: &'a str,
        signed_challenge: &'a str,
    },
}

/// One inbound JSON frame, as the venue sent it. A feed's data stays untyped:
/// the client forwards it, and only its control replies are read here.
/// Shared, so each fan-out reader's clone costs a refcount, not the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedFrame(Arc<Value>);

impl Serialize for FeedFrame {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl std::str::FromStr for FeedFrame {
    type Err = serde_json::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        serde_json::from_str(text).map(|value| Self(Arc::new(value)))
    }
}

impl FeedFrame {
    /// The feed a data frame belongs to, when it names one.
    pub fn feed(&self) -> Option<&str> {
        self.0.get("feed").and_then(Value::as_str)
    }

    /// The control reply this frame is; `None` for feed data, an unknown
    /// `event` included.
    pub(super) fn control(&self) -> Option<Control<'_>> {
        let event = ControlEvent::deserialize(self.0.get("event")?).ok()?;
        let message = self.0.get("message").and_then(Value::as_str);
        Some(match event {
            ControlEvent::Error => Control::Error(message),
            ControlEvent::Challenge => Control::Challenge(message),
            ControlEvent::Pong | ControlEvent::Subscribed | ControlEvent::Info => Control::Ack,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ControlEvent {
    Error,
    Pong,
    Subscribed,
    Challenge,
    Info,
}

/// A reply the client consumes instead of forwarding.
pub(super) enum Control<'a> {
    /// `pong`, `subscribed` or `info`: nothing to act on.
    Ack,
    /// The server-issued challenge, when the reply carries one as text.
    Challenge(Option<&'a str>),
    /// The venue's `error` event, with its message when it is text.
    Error(Option<&'a str>),
}
