//! Shared Spot market and order vocabulary.

use serde::{Deserialize, Serialize};
use strum::{Display, EnumIter, EnumString};

/// Execution venues accepted by the Spot `AssetPairs` query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "clap",
    derive(clap::ValueEnum),
    value(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PairVenue {
    International,
    BitnomialExchange,
}

impl PairVenue {
    /// The suffix Kraken appends to this venue's REST keys and pair aliases.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::International => "",
            Self::BitnomialExchange => ":BTNL",
        }
    }

    /// The pair without its qualifier, and the venue it selects.
    #[must_use]
    pub fn split_qualified(pair: &str) -> Option<(&str, Self)> {
        let (name, suffix) = pair.split_at(pair.find(':')?);
        let venue = Self::BitnomialExchange;
        (!name.is_empty() && suffix.eq_ignore_ascii_case(venue.suffix())).then_some((name, venue))
    }
}

/// Order side. Shared by order requests and the `trade` channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Display, EnumString)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum OrderSide {
    Buy,
    Sell,
}

/// Order type — the ten execution models the `add_order` schema accepts
/// (<https://docs.kraken.com/api/docs/websocket-v2/add_order>). Also decodes the `trade`
/// channel's taker `ord_type`, where only `limit`/`market` occur.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Display, EnumString, EnumIter,
)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum OrderType {
    Limit,
    Market,
    Iceberg,
    StopLoss,
    StopLossLimit,
    TakeProfit,
    TakeProfitLimit,
    TrailingStop,
    TrailingStopLimit,
    SettlePosition,
}
