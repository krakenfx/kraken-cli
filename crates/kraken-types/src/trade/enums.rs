//! The order vocabulary. kraken-core already spells `Side`, `OrderType`,
//! `TimeInForce` and `TriggerKind` with the SDK's variants and wire strings, so
//! those are its enums under the SDK's names rather than copies.

use super::error::UnknownToken;
pub use kraken_core::{OrderSide as Side, OrderType, TimeInForce, TriggerReference as TriggerKind};
use serde::{Deserialize, Deserializer, de::IntoDeserializer as _};
use std::str::FromStr;

/// A single Kraken `oflags` token. `reduce_only` is NOT an oflag (top-level
/// request bool).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OFlag {
    /// Wire `post`: post-only — reject the order rather than take liquidity.
    Post,
    /// Wire `fcib`: prefer fees charged in the base currency.
    Fcib,
    /// Wire `fciq`: prefer fees charged in the quote currency.
    Fciq,
    /// Wire `nompp`: disable market-price protection on market orders.
    Nompp,
    /// Not in the SDK: wire `viqc`, volume in the quote currency. Kraken still
    /// documents it and the CLI has always sent it.
    Viqc,
}

/// Self-trade-prevention behaviour, in its REST kebab-case spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StpType {
    /// Wire `cancel-newest`: on self-match, cancel the incoming (newer) order.
    CancelNewest,
    /// Wire `cancel-oldest`: on self-match, cancel the resting (older) order.
    CancelOldest,
    /// Wire `cancel-both`: on self-match, cancel both orders.
    CancelBoth,
}

impl FromStr for OFlag {
    type Err = UnknownToken;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        wire_token(raw)
    }
}

impl FromStr for StpType {
    type Err = UnknownToken;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        wire_token(raw)
    }
}

/// A value from its exact wire spelling, as serde derives it.
pub(crate) fn wire_token<T: for<'de> Deserialize<'de>>(raw: &str) -> Result<T, UnknownToken> {
    T::deserialize(raw.into_deserializer())
        .map_err(|_: serde::de::value::Error| UnknownToken(raw.to_owned()))
}

/// Kraken's `oflags` CSV (`"post,fcib"`) as the SDK's set.
pub(crate) fn oflags_from_wire(csv: &str) -> Result<Vec<OFlag>, UnknownToken> {
    csv.split(',').map(str::parse).collect()
}

pub(crate) fn deserialize_oflags<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<OFlag>>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|csv| oflags_from_wire(&csv))
        .transpose()
        .map_err(serde::de::Error::custom)
}

/// Kraken's REST batch spells it `GTC`, the WS and the SDK `gtc`; both mean one
/// value.
pub(crate) fn deserialize_time_in_force<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<TimeInForce>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|raw| wire_token(&raw.to_ascii_lowercase()))
        .transpose()
        .map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wire strings are the contract; each variant is pinned.
    #[test]
    fn every_variant_reads_from_its_wire_string() {
        for (wire, flag) in [
            ("post", OFlag::Post),
            ("fcib", OFlag::Fcib),
            ("fciq", OFlag::Fciq),
            ("nompp", OFlag::Nompp),
            ("viqc", OFlag::Viqc),
        ] {
            assert_eq!(wire.parse(), Ok(flag));
        }
        for (wire, stp) in [
            ("cancel-newest", StpType::CancelNewest),
            ("cancel-oldest", StpType::CancelOldest),
            ("cancel-both", StpType::CancelBoth),
        ] {
            assert_eq!(wire.parse(), Ok(stp));
        }
    }

    #[test]
    fn a_wire_token_is_matched_exactly() {
        assert_eq!("POST".parse::<OFlag>(), Err(UnknownToken("POST".into())));
        assert!("cancel_newest".parse::<StpType>().is_err());
    }

    #[test]
    fn an_oflags_csv_with_an_unknown_flag_is_refused() {
        assert_eq!(
            oflags_from_wire("post,fcib"),
            Ok(vec![OFlag::Post, OFlag::Fcib])
        );
        assert_eq!(
            oflags_from_wire("post,psot"),
            Err(UnknownToken("psot".into()))
        );
    }
}
