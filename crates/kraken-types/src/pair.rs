use serde::{Deserialize, Serialize};
use std::fmt;

/// A trading pair as the caller spells it (`BTC/USD`, `XBTUSD`, `AAPLx/USD`).
/// Kept verbatim: case carries meaning for tokenized assets.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Pair(String);

impl Pair {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for Pair {
    fn from(pair: String) -> Self {
        Self(pair)
    }
}

impl From<&str> for Pair {
    fn from(pair: &str) -> Self {
        Self(pair.to_owned())
    }
}

impl From<Pair> for String {
    fn from(pair: Pair) -> Self {
        pair.0
    }
}

impl fmt::Display for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
