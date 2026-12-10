use super::super::{
    FuturesError,
    engine::{Fill, OrderStatus},
    types::{OrderId, Perpetual},
};
pub use kraken_types::futures::{DeviationUnit, TriggerSignal};
use serde::{Deserialize, Serialize};

/// A futures order type; serde and `Display` spell the CLI token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum OrderType {
    Market,
    Limit,
    Post,
    Stop,
    TakeProfit,
    Ioc,
    TrailingStop,
    Fok,
}

/// A price an order type may not take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display)]
pub enum PriceField {
    #[strum(serialize = "limit price")]
    Price,
    #[strum(serialize = "stop price")]
    StopPrice,
}

/// What placing one order did. `message` explains a non-fill outcome.
#[derive(Debug)]
pub struct OrderPlacement {
    pub order_id: OrderId,
    pub status: OrderStatus,
    pub fills: Vec<Fill>,
    pub message: Option<String>,
}

/// One batch row's outcome; a refused row never stops the rows after it.
#[derive(Debug)]
pub struct BatchOrderResult {
    pub symbol: Perpetual,
    pub outcome: BatchOutcome,
}

#[derive(Debug)]
pub enum BatchOutcome {
    /// Resting, or filled in whole or part.
    Placed(OrderId),
    /// Accepted, but an IOC or FOK found no depth: nothing rests or filled.
    Unfilled {
        order_id: OrderId,
        status: OrderStatus,
        message: Option<String>,
    },
    Rejected(FuturesError),
    /// The venue gave no ticker for the row's symbol.
    NoMarketData,
}
