use super::OrderType;
use serde::{Deserialize, Serialize};

/// An order's execution model, as Kraken reports it. Wider than what the CLI
/// can place: the exchange also reports types it creates itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ReportedOrderType {
    Market,
    Limit,
    Iceberg,
    StopLoss,
    TakeProfit,
    StopLossLimit,
    TakeProfitLimit,
    TrailingStop,
    TrailingStopLimit,
    SettlePosition,
    StopLossProfit,
    StopLossProfitLimit,
    StopLossAndLimit,
    LiquidatePosition,
}

/// The types an order can be placed as; the last four only come back.
impl From<OrderType> for ReportedOrderType {
    fn from(kind: OrderType) -> Self {
        match kind {
            OrderType::Market => Self::Market,
            OrderType::Limit => Self::Limit,
            OrderType::Iceberg => Self::Iceberg,
            OrderType::StopLoss => Self::StopLoss,
            OrderType::TakeProfit => Self::TakeProfit,
            OrderType::StopLossLimit => Self::StopLossLimit,
            OrderType::TakeProfitLimit => Self::TakeProfitLimit,
            OrderType::TrailingStop => Self::TrailingStop,
            OrderType::TrailingStopLimit => Self::TrailingStopLimit,
            OrderType::SettlePosition => Self::SettlePosition,
        }
    }
}
