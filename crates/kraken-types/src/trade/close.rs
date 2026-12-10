//! The SDK's conditional-close (OTO) leg.

use super::{
    enums::{OrderType, wire_token},
    error::UnknownToken,
    price::Price,
};
use serde::Deserialize;
use std::str::FromStr;

/// Order-type subset valid as a conditional-close arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloseOrderType {
    /// Wire `limit` — close at a fixed price.
    Limit,
    /// Wire `stop-loss` — market close once the stop trigger is touched.
    StopLoss,
    /// Wire `take-profit` — market close once the profit trigger is touched.
    TakeProfit,
    /// Wire `stop-loss-limit` — limit close (limit leg in `price2`) after the
    /// stop trigger.
    StopLossLimit,
    /// Wire `take-profit-limit` — limit close after the profit trigger.
    TakeProfitLimit,
    /// Wire `trailing-stop` — requires a positive relative price.
    TrailingStop,
    /// Wire `trailing-stop-limit` — both price legs relative.
    TrailingStopLimit,
}

impl CloseOrderType {
    /// The corresponding [`OrderType`], for the shared validators.
    pub(crate) fn to_order_type(self) -> OrderType {
        match self {
            CloseOrderType::Limit => OrderType::Limit,
            CloseOrderType::StopLoss => OrderType::StopLoss,
            CloseOrderType::TakeProfit => OrderType::TakeProfit,
            CloseOrderType::StopLossLimit => OrderType::StopLossLimit,
            CloseOrderType::TakeProfitLimit => OrderType::TakeProfitLimit,
            CloseOrderType::TrailingStop => OrderType::TrailingStop,
            CloseOrderType::TrailingStopLimit => OrderType::TrailingStopLimit,
        }
    }
}

impl FromStr for CloseOrderType {
    type Err = UnknownToken;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        wire_token(raw)
    }
}

/// Spot OTO/bracket close primitive; renders under the wire `close[...]`
/// bracket.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionalClose {
    /// Close-leg order type; wire `close[ordertype]`.
    pub ordertype: CloseOrderType,
    /// The limit price for a `limit` close, the trigger price otherwise.
    pub price: Price,
    /// The limit leg of a `*-limit` close type.
    #[serde(default)]
    pub price2: Option<Price>,
}

impl ConditionalClose {
    pub fn new(ordertype: CloseOrderType, price: impl Into<Price>) -> Self {
        Self {
            ordertype,
            price: price.into(),
            price2: None,
        }
    }

    #[must_use]
    pub fn price2(mut self, price2: impl Into<Price>) -> Self {
        self.price2 = Some(price2.into());
        self
    }
}
