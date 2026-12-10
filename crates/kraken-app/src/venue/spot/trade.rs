//! Order entry on the signed-in Spot account, under the SDK's trade names.

use crate::{
    errors::{KrakenError, Result},
    venue::{Venue, rest_bridge},
};
use kraken_contract::{
    order::{self as args, OrderRef},
    value_types::AssetClass,
};
use kraken_rest::{
    CommaList, Pair,
    spot::{
        SpotRest,
        trading::{
            self as rest, BatchPlaced, Cancelled, DeadManSwitch, OrderAdded, OrderAmended,
            OrderEdited, OrderKind, OrderPrice, OrderTag,
        },
    },
};
use kraken_types::{
    OrderReply, TxId, VenuePair,
    trade::{
        AddOrderBatchRequest, BatchOrderEntry, CancelOrderBatchRequest, OrderRequest,
        OrderType as Type, Price, ValidOrder,
    },
};
use kraken_workspace::receipt::CancelCount;
use rust_decimal::Decimal;

pub(crate) struct Trade(pub(super) Venue<SpotRest>);

/// An order Kraken accepted: its acknowledgement, published as sent, and the
/// txid it assigned. A validate-only request is assigned none.
pub(crate) struct Placed {
    pub(crate) reply: OrderAdded,
    pub(crate) txid: Option<TxId>,
}

impl From<OrderAdded> for Placed {
    fn from(reply: OrderAdded) -> Self {
        let txid = reply
            .txid
            .as_ref()
            .and_then(|ids| ids.first())
            .map(|id| TxId::new(id.to_string()));
        Self { reply, txid }
    }
}

// Functions, not `From`: both sides of these two conversions are foreign types.

/// A cancel Kraken answers with a count, not the orders it closed.
fn counted(Cancelled { count, pending }: Cancelled) -> CancelCount {
    CancelCount {
        count: count.into(),
        pending,
    }
}

fn order_ref(order: OrderRef) -> rest::OrderRef {
    match order {
        OrderRef::Txid(txid) => rest::OrderRef::Txid(txid.as_str().into()),
        OrderRef::ClientOrderId(id) => rest::OrderRef::ClientOrderId(id),
    }
}

impl Trade {
    pub(crate) async fn order(
        &self,
        order: &ValidOrder,
        asset_class: Option<AssetClass>,
    ) -> Result<Placed> {
        let request = add_order(order.request(), asset_class)?;
        self.0.sign(&request).await.map(Placed::from)
    }

    pub(crate) async fn order_batch(
        &self,
        batch: &AddOrderBatchRequest,
        asset_class: Option<AssetClass>,
    ) -> Result<BatchPlaced> {
        self.0.sign(&add_order_batch(batch, asset_class)).await
    }

    pub(crate) async fn order_amend(
        &self,
        args: args::Amend,
    ) -> Result<OrderReply<TxId, OrderAmended>> {
        let order = order_ref(OrderRef::try_from(&args)?);
        let args::Amend {
            txid: _,
            cl_ord_id: _,
            order_qty,
            display_qty,
            limit_price,
            trigger_price,
            pair,
            post_only,
            deadline,
        } = args;
        let request = rest::AmendOrder {
            order,
            order_qty: order_qty.map(Into::into),
            display_qty: display_qty.map(Into::into),
            limit_price: limit_price.map(OrderPrice::from),
            trigger_price: trigger_price.map(OrderPrice::from),
            pair: pair.as_deref().map(order_pair),
            post_only,
            deadline,
        };
        let details = self.0.sign(&request).await?;
        let order_id = match request.order {
            rest::OrderRef::Txid(id) => Some(TxId::new(id.as_str())),
            rest::OrderRef::ClientOrderId(_) => None,
        };
        Ok(OrderReply { order_id, details })
    }

    /// The SDK has no EditOrder, so this one stays on kraken-rest when the
    /// rest of the namespace moves.
    pub(crate) async fn order_edit(
        &self,
        args: args::Edit,
    ) -> Result<OrderReply<TxId, OrderEdited>> {
        let args::Edit {
            txid,
            volume,
            price,
            pair,
        } = args;
        let request = rest::EditOrder {
            txid: txid.into(),
            volume: volume.map(Into::into),
            price: price.map(OrderPrice::from),
            pair: pair.as_deref().map(order_pair),
        };
        let details: OrderEdited = self.0.sign(&request).await?;
        Ok(OrderReply {
            order_id: Some(TxId::new(details.txid.as_str())),
            details,
        })
    }

    pub(crate) async fn cancel(&self, order: OrderRef) -> Result<CancelCount> {
        let request = rest::CancelOrder {
            order: order_ref(order),
        };
        self.0.sign(&request).await.map(counted)
    }

    pub(crate) async fn cancel_batch(&self, batch: CancelOrderBatchRequest) -> Result<Cancelled> {
        self.0.sign(&rest::CancelOrderBatch::from(batch)).await
    }

    pub(crate) async fn cancel_all(&self) -> Result<CancelCount> {
        self.0.sign(&rest::CancelAll::default()).await.map(counted)
    }

    pub(crate) async fn cancel_all_orders_after(&self, timeout: u64) -> Result<DeadManSwitch> {
        self.0.sign(&rest::CancelAllOrdersAfter { timeout }).await
    }
}

fn order_pair(pair: &str) -> Pair {
    VenuePair::qualified_rest_name(pair).map_or_else(|| Pair::from(pair), Pair::from)
}

/// Kraken's AddOrder for a validated request; every field reaches the body.
fn add_order(request: &OrderRequest, asset_class: Option<AssetClass>) -> Result<rest::AddOrder> {
    let OrderRequest {
        side,
        pair,
        volume,
        order_type,
        price,
        price2,
        leverage,
        oflags,
        reduce_only,
        stp_type,
        trigger,
        time_in_force,
        display_vol,
        start_time,
        expire_time,
        deadline,
        userref,
        cl_ord_id,
        conditional_close,
        validate,
    } = request;
    Ok(rest::AddOrder {
        pair: order_pair(pair),
        side: *side,
        volume: *volume,
        kind: order_kind(*order_type, *price, *price2, *display_vol, *trigger)?,
        leverage: leverage.map(|leverage| leverage.to_string()),
        reduce_only: *reduce_only == Some(true),
        time_in_force: time_in_force.map(Into::into),
        starttm: start_time.clone(),
        expiretm: expire_time.clone(),
        tag: order_tag(*userref, cl_ord_id.as_ref())?,
        oflags: CommaList::from(oflags.iter().copied().map(Into::into).collect::<Vec<_>>()),
        stptype: stp_type.map(Into::into),
        close: conditional_close.as_ref().map(|close| rest::CloseOrder {
            kind: close.ordertype.into(),
            price: Some(close.price.into()),
            price2: close.price2.map(Into::into),
        }),
        deadline: deadline.clone(),
        validate: *validate,
        asset_class: asset_class.map(rest_bridge::asset_class),
    })
}

fn order_tag(
    userref: Option<i32>,
    cl_ord_id: Option<&kraken_types::ClOrdId>,
) -> Result<Option<OrderTag>> {
    match (userref, cl_ord_id) {
        (Some(_), Some(_)) => {
            Err(kraken_types::trade::TradeError::ConflictingOrderIdentifiers.into())
        }
        (Some(userref), None) => Ok(Some(OrderTag::UserRef(userref))),
        (None, Some(id)) => Ok(Some(OrderTag::ClientOrderId(id.as_str().to_owned()))),
        (None, None) => Ok(None),
    }
}

/// One order type and the prices it takes, as Kraken's body carries them.
/// [`OrderRequest::validate`] has already refused a missing leg; one still
/// missing here is refused, never sent as a guess.
fn order_kind(
    order_type: Type,
    price: Option<Price>,
    price2: Option<Price>,
    display_vol: Option<Decimal>,
    trigger: Option<kraken_types::trade::TriggerKind>,
) -> Result<OrderKind> {
    let missing =
        |leg: &str| KrakenError::Validation(format!("{order_type} orders require a `{leg}`"));
    let first = || price.map(OrderPrice::from).ok_or_else(|| missing("price"));
    let second = || {
        price2
            .map(OrderPrice::from)
            .ok_or_else(|| missing("price2"))
    };
    Ok(match order_type {
        Type::Market => OrderKind::Market,
        Type::Limit => OrderKind::Limit { price: first()? },
        Type::Iceberg => OrderKind::Iceberg {
            price: first()?,
            display_volume: display_vol.ok_or_else(|| missing("displayvol"))?,
        },
        Type::StopLoss => OrderKind::StopLoss {
            trigger_price: first()?,
            trigger,
        },
        Type::TakeProfit => OrderKind::TakeProfit {
            trigger_price: first()?,
            trigger,
        },
        Type::StopLossLimit => OrderKind::StopLossLimit {
            trigger_price: first()?,
            limit_price: second()?,
            trigger,
        },
        Type::TakeProfitLimit => OrderKind::TakeProfitLimit {
            trigger_price: first()?,
            limit_price: second()?,
            trigger,
        },
        Type::TrailingStop => OrderKind::TrailingStop {
            offset: first()?,
            trigger,
        },
        Type::TrailingStopLimit => OrderKind::TrailingStopLimit {
            offset: first()?,
            limit_offset: second()?,
            trigger,
        },
        Type::SettlePosition => OrderKind::SettlePosition { price: first()? },
    })
}

fn add_order_batch(
    batch: &AddOrderBatchRequest,
    asset_class: Option<AssetClass>,
) -> rest::AddOrderBatch {
    let AddOrderBatchRequest {
        pair,
        orders,
        deadline,
        validate,
    } = batch;
    rest::AddOrderBatch {
        orders: orders.iter().map(batch_order).collect(),
        pair: order_pair(pair),
        asset_class: asset_class.map(rest_bridge::asset_class),
        deadline: deadline.clone(),
        validate: *validate,
    }
}

/// One batch entry in Kraken's body; every field reaches it.
fn batch_order(entry: &BatchOrderEntry) -> rest::BatchOrder {
    let BatchOrderEntry {
        ordertype,
        side,
        volume,
        price,
        price2,
        leverage,
        reduce_only,
        stp_type,
        trigger,
        display_vol,
        start_time,
        expire_time,
        cl_ord_id,
        userref,
        oflags,
        time_in_force,
        conditional_close,
    } = entry;
    rest::BatchOrder {
        ordertype: (*ordertype).into(),
        side: *side,
        volume: *volume,
        displayvol: *display_vol,
        price: price.map(Into::into),
        price2: price2.map(Into::into),
        trigger: *trigger,
        leverage: leverage.map(|leverage| leverage.to_string()),
        reduce_only: *reduce_only,
        stptype: stp_type.map(Into::into),
        oflags: oflags
            .as_ref()
            .filter(|flags| !flags.is_empty())
            .map(|flags| {
                CommaList::from(flags.iter().copied().map(Into::into).collect::<Vec<_>>())
            }),
        timeinforce: time_in_force.map(Into::into),
        starttm: start_time.clone(),
        expiretm: expire_time.clone(),
        userref: *userref,
        cl_ord_id: cl_ord_id.as_ref().map(|id| id.as_str().to_owned()),
        close: conditional_close.as_ref().map(|close| rest::BatchClose {
            ordertype: close.ordertype.into(),
            price: Some(close.price.into()),
            price2: close.price2.map(Into::into),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::limit_order_args;
    use kraken_contract::order::Buy;
    use serde_json::Value;

    /// The AddOrder body the arguments reach Kraken as.
    fn body(order: args::OrderRequest) -> Value {
        let asset_class = order.asset_class;
        let request = OrderRequest::try_from(&Buy {
            order,
            volume: Some("0.01".parse().unwrap()),
            spend: None,
        })
        .unwrap();
        let order = ValidOrder::try_from(request).unwrap();
        serde_json::to_value(add_order(order.request(), asset_class).unwrap()).unwrap()
    }

    #[test]
    fn only_qualified_order_pairs_use_the_venue_altname() {
        for (typed, wire) in [
            ("BTC/USD:BTNL", "XBTUSD:BTNL"),
            ("btc/usd:btnl", "XBTUSD:BTNL"),
            ("BTC/USD", "BTC/USD"),
        ] {
            let mut args = limit_order_args();
            args.pair = typed.to_owned();
            assert_eq!(body(args)["pair"], wire);
            assert_eq!(order_pair(typed).as_str(), wire);
        }
    }

    #[test]
    fn valid_limit_order() {
        let params = body(limit_order_args());
        assert_eq!(params["ordertype"], "limit");
        assert_eq!(params["price"], "50000");
    }

    #[test]
    fn valid_market_order_no_price() {
        let mut a = limit_order_args();
        a.r#type = "market".into();
        a.price = None;
        let params = body(a);
        assert_eq!(params["ordertype"], "market");
        assert!(params.get("price").is_none(), "{params}");
    }

    #[test]
    fn iceberg_with_displayvol_ok() {
        let mut a = limit_order_args();
        a.r#type = "iceberg".into();
        a.displayvol = Some("0.001".parse().unwrap());
        let params = body(a);
        assert_eq!(params["displayvol"], "0.001");
    }

    #[test]
    fn price2_accepted_on_stop_loss_limit() {
        let mut a = limit_order_args();
        a.r#type = "stop-loss-limit".into();
        a.price2 = Some("49000".parse().unwrap());
        let params = body(a);
        assert_eq!(params["price2"], "49000");
    }

    #[test]
    fn price2_accepted_on_take_profit_limit() {
        let mut a = limit_order_args();
        a.r#type = "take-profit-limit".into();
        a.price2 = Some("55000".parse().unwrap());
        assert_eq!(body(a)["price2"], "55000");
    }

    #[test]
    fn price2_accepted_on_trailing_stop_limit() {
        let mut a = limit_order_args();
        a.r#type = "trailing-stop-limit".into();
        a.price = Some("+50".parse().unwrap());
        a.price2 = Some("+100".parse().unwrap());
        assert_eq!(body(a)["price2"], "+100");
    }

    #[test]
    fn trigger_accepted_on_stop_loss() {
        let mut a = limit_order_args();
        a.r#type = "stop-loss".into();
        a.trigger = Some("last".into());
        let params = body(a);
        assert_eq!(params["trigger"], "last");
    }

    #[test]
    fn trigger_accepted_on_trailing_stop() {
        let mut a = limit_order_args();
        a.r#type = "trailing-stop".into();
        a.price = Some("+50".parse().unwrap());
        a.trigger = Some("index".into());
        assert_eq!(body(a)["trigger"], "index");
    }

    #[test]
    fn trigger_value_index_ok() {
        let mut a = limit_order_args();
        a.r#type = "take-profit".into();
        a.trigger = Some("index".into());
        assert_eq!(body(a)["trigger"], "index");
    }

    #[test]
    fn userref_alone_ok() {
        let mut a = limit_order_args();
        a.userref = Some(12345);
        let params = body(a);
        assert_eq!(params["userref"], 12345);
        assert!(params.get("cl_ord_id").is_none());
    }

    #[test]
    fn cl_ord_id_alone_ok() {
        let mut a = limit_order_args();
        a.cl_ord_id = Some("my-order".into());
        let params = body(a);
        assert_eq!(params["cl_ord_id"], "my-order");
        assert!(params.get("userref").is_none());
    }

    #[test]
    fn close_order_with_ordertype_ok() {
        let mut a = limit_order_args();
        a.close_ordertype = Some("limit".into());
        a.close_price = Some("55000".parse().unwrap());
        let params = body(a);
        assert_eq!(params["close"]["ordertype"], "limit");
        assert_eq!(params["close"]["price"], "55000");
    }

    #[test]
    fn all_optional_params_mapped() {
        let mut a = limit_order_args();
        a.leverage = Some(2);
        a.reduce_only = true;
        a.timeinforce = Some("GTC".into());
        a.start_time = Some("0".into());
        a.expire_time = Some("+3600".into());
        a.oflags = Some("post,fcib".into());
        a.stptype = Some("cancel-newest".into());
        a.deadline = Some("2026-03-01T18:00:00Z".into());
        a.validate = true;
        a.cl_ord_id = Some("test-123".into());
        a.asset_class = Some(AssetClass::TokenizedAsset);
        let params = body(a);
        assert_eq!(params["leverage"], "2");
        assert_eq!(params["reduce_only"], true);
        assert_eq!(params["timeinforce"], "GTC");
        assert_eq!(params["starttm"], "0");
        assert_eq!(params["expiretm"], "+3600");
        assert_eq!(params["oflags"], "post,fcib");
        assert_eq!(params["stptype"], "cancel-newest");
        assert_eq!(params["deadline"], "2026-03-01T18:00:00Z");
        assert_eq!(params["validate"], true);
        assert_eq!(params["cl_ord_id"], "test-123");
        assert_eq!(params["asset_class"], "tokenized_asset");
    }

    #[test]
    fn a_relative_price_is_sent_verbatim() {
        let mut a = limit_order_args();
        a.r#type = "trailing-stop".into();
        a.price = Some("+50".parse().unwrap());
        assert_eq!(body(a)["price"], "+50");
    }

    #[test]
    fn an_order_by_txid_reaches_the_wire_as_txid() {
        let order = order_ref(OrderRef::Txid(TxId::new("OXXXXX")));
        assert_eq!(
            serde_json::to_value(order).unwrap(),
            serde_json::json!({ "txid": "OXXXXX" })
        );
    }

    #[test]
    fn an_order_by_client_id_reaches_the_wire_as_cl_ord_id() {
        let order = order_ref(OrderRef::ClientOrderId("my-id".into()));
        assert_eq!(
            serde_json::to_value(order).unwrap(),
            serde_json::json!({ "cl_ord_id": "my-id" })
        );
    }

    /// A batch file round-trips onto the wire: each order reaches Kraken in the
    /// spelling the file gave it.
    #[test]
    fn a_batch_file_reaches_the_wire_as_written() {
        let entries = serde_json::json!([
            {"ordertype":"stop-loss-limit","type":"sell","volume":"0.50","price":"48000",
             "price2":"-100","leverage":"2","reduce_only":true,"stptype":"cancel-both",
             "trigger":"index","starttm":"+60","expiretm":"0","cl_ord_id":"grid-1",
             "oflags":"post,fciq","timeinforce":"GTC",
             "close":{"ordertype":"limit","price":"52000"}},
            {"ordertype":"iceberg","type":"buy","volume":"1","price":"+1.5%","displayvol":"0.1"}
        ]);
        for (typed, expected) in [("XBTUSD", "XBTUSD"), ("BTC/USD:BTNL", "XBTUSD:BTNL")] {
            let batch =
                AddOrderBatchRequest::new(typed, serde_json::from_value(entries.clone()).unwrap());
            batch.validate().unwrap();
            let wire = serde_json::to_value(add_order_batch(&batch, None)).unwrap();
            assert_eq!(wire["orders"], entries);
            assert_eq!(wire["pair"], expected);
        }
    }
}
