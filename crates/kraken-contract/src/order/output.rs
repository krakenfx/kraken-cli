//! The order fields agents can rely on across backends. Additional venue and
//! simulator fields remain available alongside these projections.

use crate::value_types::FuturesOrderType;
use kraken_core::{OrderSide, OrderType};
use kraken_types::{
    OrderId, OrderReply, TxId,
    time::{IsoTimestamp, UnixTime},
    trade::ReportedOrderType,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;

/// A submission, edit, or cancellation identifying one order.
#[derive(Debug, Serialize, JsonSchema)]
pub struct IdentifiedOrder {
    pub order_id: OrderId,
}

/// A receipt that can also describe validation, an unresolved client ID or a
/// refused batch row. Only use an order ID when one was identified.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OrderAcknowledgement<I = OrderId> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<I>,
}

/// The common Spot receipt in live, workspace and validation modes.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SpotPlacement {
    pub mode: String,
    pub status: String,
    pub pair: String,
    pub side: OrderSide,
    #[serde(rename = "type")]
    pub order_type: OrderType,
    /// Base volume as a decimal string.
    pub volume: String,
    #[serde(flatten)]
    pub identity: OrderAcknowledgement,
}

/// The replacement ID identifies the edited Spot order. The original ID,
/// when reported, remains in `originaltxid`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SpotEdit {
    pub order_id: TxId,
    pub txid: TxId,
}

/// A live cancellation reports how many orders the venue matched. A paper
/// cancellation identifies the one order removed from the simulator.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[schemars(extend("type" = "object"))]
pub enum SpotCancel {
    #[serde(rename = "live")]
    Venue {
        /// Number of orders matched by the venue, including pending
        /// cancellations.
        count: u64,
        /// True when the venue has accepted a cancellation and completion is
        /// pending.
        #[serde(skip_serializing_if = "Option::is_none")]
        pending: Option<bool>,
        /// Exchange IDs individually confirmed as canceled. Any requested
        /// exchange ID absent from both this list and `already_gone_at_venue`
        /// is unconfirmed. Check its order status before retrying.
        #[serde(skip_serializing_if = "Option::is_none")]
        cancelled: Option<Vec<TxId>>,
        /// Workspace order IDs the venue reported were already gone.
        #[serde(skip_serializing_if = "Option::is_none")]
        already_gone_at_venue: Option<Vec<TxId>>,
        #[serde(flatten)]
        identity: OrderAcknowledgement<TxId>,
    },
    Paper(IdentifiedOrder),
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Amendment {
    /// The amendment reference, distinct from the order ID.
    pub amend_id: String,
}

pub type SpotAmend = OrderReply<TxId, Amendment>;

/// A live Futures placement. A venue reply without an ID publishes "-".
#[derive(Debug, Serialize, JsonSchema)]
pub struct FuturesPlacement {
    pub order_id: OrderId,
    pub result: String,
    pub status: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Status {
    pub status: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Edited {
    pub edit_status: Status,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Cancelled {
    pub cancel_status: Status,
}

pub type FuturesEdit = OrderReply<OrderId, Edited>;
pub type FuturesCancel = OrderReply<OrderId, Cancelled>;

/// A Spot venue row. Its order ID also keys the enclosing map.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SpotOrderRow {
    pub order_id: TxId,
    /// The execution type reported by the venue, including exchange-created
    /// types.
    pub order_type: ReportedOrderType,
    /// Opening time as Kraken's decimal Unix-second token.
    #[schemars(with = "String")]
    pub opentm: UnixTime,
    /// Expiry as Kraken's decimal Unix-second token, or zero when unset.
    #[schemars(with = "String")]
    pub expiretm: UnixTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub starttm: Option<UnixTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub closetm: Option<UnixTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "chrono::DateTime<chrono::Utc>")]
    pub opentm_iso: Option<IsoTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "chrono::DateTime<chrono::Utc>")]
    pub closetm_iso: Option<IsoTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "chrono::DateTime<chrono::Utc>")]
    pub starttm_iso: Option<IsoTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "chrono::DateTime<chrono::Utc>")]
    pub expiretm_iso: Option<IsoTimestamp>,
}

/// A row in an order list that carries its own ID.
#[derive(Debug, Serialize, JsonSchema)]
pub struct IdentifiedOrderRow<T> {
    pub order_id: OrderId,
    /// The order type in the backend's published spelling.
    pub order_type: T,
}

/// Spot query-orders maps each exchange ID to its order.
pub type QueriedOrders = BTreeMap<TxId, SpotOrderRow>;

/// Spot open orders come from the venue or the active workspace ledger.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[schemars(extend("type" = "object"))]
pub enum OpenOrders {
    Venue { open: QueriedOrders },
    Workspace(PaperOpenOrders<OrderType>),
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ClosedOrders {
    pub closed: QueriedOrders,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PaperOpenOrders<T> {
    pub open_orders: Vec<IdentifiedOrderRow<T>>,
    pub count: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FuturesOpenOrders {
    pub open_orders: Vec<IdentifiedOrderRow<kraken_types::futures::RestingOrderType>>,
}

/// A status lookup may return several orders, each identified by its exchange
/// ID.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FuturesOrderStatus {
    pub orders: Vec<IdentifiedOrder>,
}

pub type SpotPaperOrders = PaperOpenOrders<OrderType>;
pub type FuturesPaperOrders = PaperOpenOrders<FuturesOrderType>;
pub type FuturesPaperOrder = IdentifiedOrderRow<FuturesOrderType>;

/// A batch gives an ID per row when available. A refusal can have no ID.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SpotBatch {
    pub orders: Vec<BatchOrderId<TxId>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct BatchOrderId<I> {
    pub order_id: Option<I>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FuturesBatch {
    pub batch_status: Vec<OrderAcknowledgement>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PaperFuturesBatch {
    pub results: Vec<BatchOrderId<OrderId>>,
}
