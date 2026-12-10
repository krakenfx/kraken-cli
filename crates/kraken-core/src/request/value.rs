//! Scalar value objects for order requests — the typed enums that parameterize
//! `add_order` / `amend_order` / `batch_add`. The `executions` channel echoes
//! [`PriceType`] and [`TriggerReference`] back with the same tokens, so the
//! subscribe side decodes with these rather than duplicate enums.
//!
//! Source: the enum value sets are the ones the `add_order` params accept
//! (<https://docs.kraken.com/api/docs/websocket-v2/add_order>).
//!
//! Each serializes to its exact wire token (`serde`) and parses the same token
//! case-insensitively (`strum`), so an invalid value is rejected at the command
//! boundary rather than sent on the wire. Primitives shared with the subscribe
//! side ([`OrderSide`](crate::OrderSide), [`OrderType`](crate::OrderType)) live
//! in [`crate`].

use serde::{Deserialize, Serialize};
use strum::{Display, EnumString};

/// How a price is interpreted (absolute, percentage, or quote-relative).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, EnumString)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum PriceType {
    Static,
    Pct,
    Quote,
}

/// Which reference price a trigger watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, EnumString)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum TriggerReference {
    Index,
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, EnumString)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum TimeInForce {
    Gtc,
    Gtd,
    Ioc,
    Fok,
}

/// Self-trade-prevention mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, EnumString)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "clap", value(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
#[allow(clippy::enum_variant_names)]
pub enum StpType {
    CancelNewest,
    CancelOldest,
    CancelBoth,
}

/// Fee currency preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, EnumString)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum FeePreference {
    Base,
    Quote,
}

/// A userref a WebSocket order request may set: Kraken refuses a negative one
/// ("must be a number_unsigned") and one past `i32::MAX` ("Invalid arguments:
/// userref"), though acks and executions report REST's signed ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "u32")]
pub struct OrderUserref(u32);

/// Why a userref is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an order userref: give a whole number from 0 to {max}", max = i32::MAX)]
pub struct OrderUserrefError(String);

impl TryFrom<i64> for OrderUserref {
    type Error = OrderUserrefError;

    fn try_from(userref: i64) -> Result<Self, Self::Error> {
        i32::try_from(userref)
            .ok()
            .and_then(|userref| u32::try_from(userref).ok())
            .map(Self)
            .ok_or_else(|| OrderUserrefError(userref.to_string()))
    }
}

impl std::str::FromStr for OrderUserref {
    type Err = OrderUserrefError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        raw.parse::<i64>()
            .map_err(|_| OrderUserrefError(raw.to_owned()))?
            .try_into()
    }
}

impl From<OrderUserref> for u32 {
    fn from(userref: OrderUserref) -> Self {
        userref.0
    }
}

impl std::fmt::Display for OrderUserref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for OrderUserref {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OrderUserref".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "integer",
            "minimum": 0,
            "maximum": i32::MAX,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: 2147483648 passed as a `u32` and Kraken refused it.
    #[test]
    fn a_userref_past_the_signed_range_is_refused() {
        assert_eq!(
            "2147483647".parse::<OrderUserref>().map(u32::from),
            Ok(2_147_483_647)
        );
        for raw in ["2147483648", "-9", "4294967296", "x"] {
            let err = raw.parse::<OrderUserref>().unwrap_err();
            assert_eq!(
                err.to_string(),
                format!(
                    "{raw:?} is not an order userref: give a whole number from 0 to 2147483647"
                )
            );
        }
    }

    #[test]
    fn a_decoded_userref_is_held_to_the_range() {
        assert!(serde_json::from_str::<OrderUserref>("2147483648").is_err());
        assert!(serde_json::from_str::<OrderUserref>("-1").is_err());
        assert_eq!(
            serde_json::to_string(&serde_json::from_str::<OrderUserref>("7").unwrap()).unwrap(),
            "7"
        );
    }
}
