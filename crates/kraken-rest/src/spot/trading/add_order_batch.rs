use super::{CloseOrderKind, OrderPrice, PlacementTimeInForce, SelfTradePrevention};
use crate::{
    CommaList, Delivery, Id, Pair,
    spot::{
        AssetClass, Endpoint, OrderFlag, OrderType, Private, Trigger, account::Order,
        sealed::Sealed,
    },
};
use kraken_core::OrderSide;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

/// `POST /0/private/AddOrderBatch`: up to 15 orders on one pair, placed or
/// rejected together. Never resent after a timeout.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddOrderBatch {
    pub orders: Vec<BatchOrder>,
    pub pair: Pair,
    pub asset_class: Option<AssetClass>,
    pub deadline: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub validate: bool,
}

/// One order of a batch, in Kraken's own field names. The pair is the batch's,
/// sent once at the top level.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchOrder {
    pub ordertype: OrderType,
    #[serde(rename = "type")]
    pub side: OrderSide,
    #[serde(with = "crate::decimal::string")]
    pub volume: Decimal,
    #[serde(with = "crate::decimal::string::option")]
    pub displayvol: Option<Decimal>,
    pub price: Option<OrderPrice>,
    pub price2: Option<OrderPrice>,
    pub trigger: Option<Trigger>,
    pub leverage: Option<String>,
    pub reduce_only: Option<bool>,
    pub stptype: Option<SelfTradePrevention>,
    pub oflags: Option<CommaList<OrderFlag>>,
    pub timeinforce: Option<PlacementTimeInForce>,
    pub starttm: Option<String>,
    pub expiretm: Option<String>,
    pub userref: Option<i32>,
    pub cl_ord_id: Option<String>,
    pub close: Option<BatchClose>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchClose {
    pub ordertype: CloseOrderKind,
    pub price: Option<OrderPrice>,
    pub price2: Option<OrderPrice>,
}

/// One receipt per batch entry, including individually rejected entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchPlaced {
    #[serde(serialize_with = "serialize_results")]
    pub orders: Vec<BatchOrderResult>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchOrderResult {
    pub txid: Option<Id<Order>>,
    pub descr: Option<super::PlacedDescription>,
    pub error: Option<String>,
}

fn serialize_results<S: serde::Serializer>(
    orders: &[BatchOrderResult],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(orders.iter().map(|order| kraken_types::OrderReply {
        order_id: order.txid.as_ref(),
        details: order,
    }))
}

impl Sealed for AddOrderBatch {}
impl Endpoint for AddOrderBatch {
    const PATH: &'static str = "AddOrderBatch";
    type Access = Private;
    type Response = BatchPlaced;

    /// A dry run places nothing, so it may be resent like a read.
    fn delivery(&self) -> Delivery {
        Delivery::once_if(!self.validate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::envelope::decode_fixture;

    #[test]
    fn decodes_the_batch_acknowledgement() {
        let placed: BatchPlaced = decode_fixture("AddOrderBatch.json").unwrap();
        assert_eq!(placed.orders.len(), 2);
    }
}
