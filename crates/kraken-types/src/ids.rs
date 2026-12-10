//! The SDK's order id newtypes.

use crate::ClOrdIdError;
use std::fmt;

/// A UUID's hyphenated length, and where its hyphens sit.
const UUID_LEN: usize = 36;
const UUID_HYPHENS: [usize; 4] = [8, 13, 18, 23];
/// A UUID written as bare hex.
const HEX_LEN: usize = 32;
/// The longest free-text client order id Kraken takes.
const FREE_TEXT_MAX: usize = 18;

/// Spot transaction ID, e.g. `"OBE25Z-GZRP2-6YWYZI"`. Opaque wire token.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct TxId(String);

impl TxId {
    /// Wrap a txid string verbatim — opaque wire token, no format validation.
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for TxId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

/// An order ID in its own backend. Live Spot uses transaction IDs such as
/// `OBE25Z-GZRP2-6YWYZI`, Futures uses UUIDs, and simulators use IDs such
/// as `PAPER-00001` and `FP-00001`. Workspaces mirror live exchange IDs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct OrderId(String);

impl OrderId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for OrderId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl From<&str> for OrderId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

impl fmt::Display for OrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A mirrored Spot order is journalled under its venue transaction ID.
impl From<&TxId> for OrderId {
    fn from(txid: &TxId) -> Self {
        Self::from(txid.as_str())
    }
}

impl From<&OrderId> for TxId {
    fn from(id: &OrderId) -> Self {
        Self::new(id.as_str())
    }
}

/// The exchange order ID beside the operation-specific receipt fields.
/// Validation or a client-ID-only acknowledgement can leave the ID unknown.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OrderReply<I, R> {
    pub order_id: Option<I>,
    #[serde(flatten)]
    pub details: R,
}

/// Client order id. Accepted formats: 36-char UUID, 32-char hex (no dashes),
/// or up to 18 ASCII alphanumerics plus `_`/`-`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct ClOrdId(String);

impl ClOrdId {
    /// Construct from a caller-supplied string with format validation. The
    /// SDK parses the UUID form with the `uuid` crate; its shape is checked
    /// here instead, as the crate has no use for the rest of it.
    pub fn new(s: impl Into<String>) -> Result<Self, ClOrdIdError> {
        let s = s.into();
        if s.is_empty() {
            return Err(ClOrdIdError::Empty);
        }
        if is_hyphenated_uuid(&s) || is_bare_hex(&s) || is_free_text(&s) {
            return Ok(Self(s));
        }
        Err(ClOrdIdError::InvalidFormat)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Batch files are caller input, so they get [`ClOrdId::new`]'s rules, not
/// the SDK's lenient decode of a server echo.
impl TryFrom<String> for ClOrdId {
    type Error = ClOrdIdError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::new(s)
    }
}

impl fmt::Display for ClOrdId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_hyphenated_uuid(s: &str) -> bool {
    s.len() == UUID_LEN
        && s.char_indices().all(|(i, c)| {
            if UUID_HYPHENS.contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn is_bare_hex(s: &str) -> bool {
    s.len() == HEX_LEN && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_free_text(s: &str) -> bool {
    s.len() <= FREE_TEXT_MAX
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_order_id_takes_each_accepted_format() {
        for id in [
            "123e4567-e89b-42d3-a456-426614174000",
            "123e4567e89b42d3a456426614174000",
            "my_order-18chars_x",
        ] {
            assert!(ClOrdId::new(id).is_ok(), "{id}");
        }
    }

    #[test]
    fn a_client_order_id_outside_the_formats_is_refused() {
        assert_eq!(ClOrdId::new(""), Err(ClOrdIdError::Empty));
        for id in [
            "nineteen-characters",
            "has space",
            "123e4567-e89b-42d3-a456-42661417400g",
        ] {
            assert_eq!(ClOrdId::new(id), Err(ClOrdIdError::InvalidFormat), "{id}");
        }
    }
}
