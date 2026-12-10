use super::{Cursor, Window, trades::Fill};
use crate::{
    CommaList, Delivery, Id, KeyedRows, Pair, UnixTime,
    decimal::DecimalVisitor,
    spot::{
        AssetClass, Endpoint, OrderFlag, OrderNote, OrderStatus, OrderType, Private,
        RebaseMultiplier, TimeInForce, Trigger, sealed::Sealed,
    },
};
use kraken_core::OrderSide;
use kraken_types::trade::Price;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_with::skip_serializing_none;
use std::fmt;

/// `POST /0/private/OpenOrders`.
#[skip_serializing_none]
#[derive(Debug, Clone, Default, Serialize)]
pub struct OpenOrdersQuery {
    /// Include each order's fill ids.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trades: bool,
    pub userref: Option<i32>,
    pub cl_ord_id: Option<String>,
    pub rebase_multiplier: Option<RebaseMultiplier>,
}

/// `POST /0/private/ClosedOrders`.
#[skip_serializing_none]
#[derive(Debug, Clone, Default, Serialize)]
pub struct ClosedOrdersQuery {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trades: bool,
    pub userref: Option<i32>,
    pub cl_ord_id: Option<String>,
    #[serde(flatten)]
    pub window: Window,
    pub closetime: Option<CloseTime>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub consolidate_taker: bool,
    pub rebase_multiplier: Option<RebaseMultiplier>,
}

/// Which of an order's times the window bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseTime {
    Open,
    Close,
    Both,
}

/// `POST /0/private/QueryOrders`.
#[skip_serializing_none]
#[derive(Debug, Clone, Default, Serialize)]
pub struct QueryOrdersQuery {
    pub txid: CommaList<Id<Order>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trades: bool,
    pub userref: Option<i32>,
    /// Explicit false returns the IDs of individual executions.
    pub consolidate_taker: Option<bool>,
    pub rebase_multiplier: Option<RebaseMultiplier>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenOrders {
    pub open: QueriedOrders,
    pub cursor: Option<Cursor>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedOrders {
    pub closed: QueriedOrders,
    /// Absent when the query asked `without_count`.
    pub count: Option<u64>,
    pub cursor: Option<Cursor>,
}

/// Orders keyed by exchange ID, in the order returned by the venue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct QueriedOrders(KeyedRows<Id<Order>, Order>);

impl std::ops::Deref for QueriedOrders {
    type Target = KeyedRows<Id<Order>, Order>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl IntoIterator for QueriedOrders {
    type Item = (Id<Order>, Order);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a QueriedOrders {
    type Item = &'a (Id<Order>, Order);
    type IntoIter = std::slice::Iter<'a, (Id<Order>, Order)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl FromIterator<(Id<Order>, Order)> for QueriedOrders {
    fn from_iter<I: IntoIterator<Item = (Id<Order>, Order)>>(orders: I) -> Self {
        Self(orders.into_iter().collect())
    }
}

/// One published row keeps its exchange identity alongside the selected view.
#[derive(Debug, Serialize)]
pub struct IdentifiedOrder<'a, T> {
    pub order_id: &'a Id<Order>,
    pub order_type: OrderType,
    #[serde(flatten)]
    pub order: T,
}

impl QueriedOrders {
    pub(in crate::spot) fn rows_with<'a, T>(
        &'a self,
        view: impl Fn(&'a Order) -> T,
    ) -> impl Iterator<Item = (&'a Id<Order>, IdentifiedOrder<'a, T>)> {
        self.iter().map(move |(id, order)| {
            (
                id,
                IdentifiedOrder {
                    order_id: id,
                    order_type: order.descr.ordertype,
                    order: view(order),
                },
            )
        })
    }
}

impl Serialize for QueriedOrders {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.rows_with(|order| order))
    }
}

/// One order, open or closed. Kraken's `vol`/`vol_exec` publish as
/// `volume`/`volume_executed`; times publish as their wire tokens.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub descr: OrderDescription,
    pub link_id: Option<String>,
    pub ext_ord_id: Option<String>,
    pub sender_sub_id: Option<String>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub displayvol: Option<Decimal>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub displayvolremain: Option<Decimal>,
    pub margin: Option<bool>,
    pub reduce_only: Option<bool>,
    /// The order that created this one, when one did. Kraken sends `"None"`
    /// as well as null for "none".
    pub refid: Option<String>,
    pub userref: Option<i64>,
    pub cl_ord_id: Option<String>,
    pub status: OrderStatus,
    pub opentm: UnixTime,
    pub closetm: Option<UnixTime>,
    pub starttm: Option<UnixTime>,
    pub expiretm: UnixTime,
    #[serde(rename(deserialize = "vol"), with = "crate::decimal::number")]
    pub volume: Decimal,
    #[serde(rename(deserialize = "vol_exec"), with = "crate::decimal::number")]
    pub volume_executed: Decimal,
    #[serde(with = "crate::decimal::number")]
    pub cost: Decimal,
    #[serde(with = "crate::decimal::number")]
    pub fee: Decimal,
    /// Average fill price.
    #[serde(with = "crate::decimal::number")]
    pub price: Decimal,
    #[serde(default, with = "crate::decimal::number::option")]
    pub stopprice: Option<Decimal>,
    #[serde(default, with = "crate::decimal::number::option")]
    pub limitprice: Option<Decimal>,
    pub misc: CommaList<OrderNote>,
    pub oflags: CommaList<OrderFlag>,
    pub trades: Option<Vec<Id<Fill>>>,
    /// Why a closed order closed.
    pub reason: Option<String>,
    pub trigger: Option<Trigger>,
    #[serde(default)]
    pub time_in_force: TimeInForce,
}

/// The order as placed. `type` publishes as `side`.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderDescription {
    pub pair: Pair,
    pub aclass: Option<AssetClass>,
    #[serde(rename(deserialize = "type"))]
    pub side: OrderSide,
    pub ordertype: OrderType,
    pub price: DescribedPrice,
    /// The second price of a two-price order type (`stop-loss-limit`).
    pub price2: DescribedPrice,
    pub leverage: String,
    /// The order in words: `buy 1.25 XBTUSD @ limit 30010.0`.
    pub order: String,
    /// The conditional close attached to it, in words; empty when none.
    pub close: String,
}

/// A described price: a number, or the signed offset a relative order was
/// placed at (`"+5.0000%"`, a trailing stop's distance). A number publishes as
/// a number, an offset in Kraken's signed form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescribedPrice(pub Price);

impl Serialize for DescribedPrice {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Price::Absolute(price) => Serialize::serialize(&price, s),
            Price::Offset { .. } => s.serialize_str(&self.0.to_rest_form()),
        }
    }
}

impl<'de> Deserialize<'de> for DescribedPrice {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(DescribedPriceVisitor)
    }
}

struct DescribedPriceVisitor;

impl<'de> de::Visitor<'de> for DescribedPriceVisitor {
    type Value = DescribedPrice;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a decimal, or a signed price offset")
    }

    /// Only an offset carries a sign; anything else decodes as every other
    /// decimal does.
    fn visit_str<E: de::Error>(self, v: &str) -> Result<DescribedPrice, E> {
        if v.starts_with(['+', '-']) {
            return v
                .parse()
                .map(DescribedPrice)
                .map_err(|e| E::custom(format!("{v:?} is not a price offset: {e}")));
        }
        DecimalVisitor.visit_str(v).map(absolute)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<DescribedPrice, E> {
        DecimalVisitor.visit_u64(v).map(absolute)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<DescribedPrice, E> {
        DecimalVisitor.visit_i64(v).map(absolute)
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<DescribedPrice, E> {
        DecimalVisitor.visit_f64(v).map(absolute)
    }

    fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<DescribedPrice, A::Error> {
        DecimalVisitor.visit_map(map).map(absolute)
    }
}

fn absolute(price: Decimal) -> DescribedPrice {
    DescribedPrice(Price::Absolute(price))
}

impl Sealed for OpenOrdersQuery {}
impl Endpoint for OpenOrdersQuery {
    const PATH: &'static str = "OpenOrders";
    type Access = Private;
    type Response = OpenOrders;

    fn delivery(&self) -> Delivery {
        Delivery::Retryable
    }
}

impl Sealed for ClosedOrdersQuery {}
impl Endpoint for ClosedOrdersQuery {
    const PATH: &'static str = "ClosedOrders";
    type Access = Private;
    type Response = ClosedOrders;

    fn delivery(&self) -> Delivery {
        Delivery::Retryable
    }

    fn normalise(&self, mut closed: ClosedOrders) -> ClosedOrders {
        closed.count = self.window.total(closed.count);
        closed
    }
}

impl Sealed for QueryOrdersQuery {}
impl Endpoint for QueryOrdersQuery {
    const PATH: &'static str = "QueryOrders";
    type Access = Private;
    type Response = QueriedOrders;

    fn delivery(&self) -> Delivery {
        Delivery::Retryable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::envelope::decode_fixture;
    use rust_decimal_macros::dec;

    #[test]
    fn an_open_order_decodes_and_renames() {
        let open: OpenOrders = decode_fixture("OpenOrders.json").unwrap();
        let order = open.open.values().next().unwrap();
        assert_eq!(order.volume_executed, dec!(0.375));
        assert_eq!(order.descr.side, OrderSide::Buy);
        assert!(order.oflags.0.contains(&OrderFlag::Fciq));
        let published = serde_json::to_value(order).unwrap();
        assert_eq!(published["descr"]["side"], "buy");
        assert!(published.get("vol").is_none());
    }

    /// Regression: one resting `--price +5%` trailing stop failed every order
    /// list with `"+5.0000%" is not a decimal`.
    #[test]
    fn a_relative_described_price_decodes_as_an_offset_and_publishes_as_sent() {
        use kraken_types::trade::PriceUnit;
        let open: OpenOrders = decode_fixture("OpenOrders.trailing.json").unwrap();
        let limit = open.open.get(&"OOHYQZ-QPWFI-P3EYG4".into()).unwrap();
        assert_eq!(
            limit.descr.price.0,
            Price::Offset {
                unit: PriceUnit::Percent,
                value: dec!(5.0000)
            }
        );
        assert_eq!(
            limit.descr.price2.0,
            Price::Offset {
                unit: PriceUnit::Quote,
                value: dec!(100.0)
            }
        );
        let published = serde_json::to_value(limit).unwrap();
        assert_eq!(published["descr"]["price"], "+5.0000%");
        assert_eq!(published["descr"]["price2"], "+100.0");
    }

    #[test]
    fn an_absolute_described_price_publishes_as_the_number_kraken_wrote() {
        let open: OpenOrders = decode_fixture("OpenOrders.json").unwrap();
        let published = serde_json::to_string(open.open.values().next().unwrap()).unwrap();
        assert!(
            published.contains(r#""price":30010.0,"price2":0,"#),
            "{published}"
        );
    }

    #[test]
    fn a_malformed_offset_names_the_value() {
        let err = serde_json::from_value::<DescribedPrice>(serde_json::json!("+5%%")).unwrap_err();
        assert!(
            err.to_string().contains("\"+5%%\" is not a price offset"),
            "{err}"
        );
    }

    #[test]
    fn an_absent_time_in_force_is_good_till_cancelled() {
        let closed: ClosedOrders = decode_fixture("ClosedOrders.json").unwrap();
        assert!(
            closed
                .closed
                .values()
                .all(|o| o.time_in_force == TimeInForce::Gtc)
        );
        assert_eq!(closed.count, Some(2));
    }

    #[test]
    fn queried_orders_share_the_order_shape() {
        let orders: QueriedOrders = decode_fixture("QueryOrders.json").unwrap();
        let order = orders.values().next().unwrap();
        assert_eq!(order.status, OrderStatus::Closed);
        assert_eq!(order.trigger, Some(Trigger::Index));
        let (id, _) = orders.iter().next().unwrap();
        let rows = serde_json::to_value(&orders).unwrap();
        let row = &rows[id.as_str()];
        assert_eq!(row["order_id"], id.as_str());
        assert_eq!(row["order_type"], row["descr"]["ordertype"]);
    }

    #[test]
    fn txids_join_into_one_parameter() {
        let query = QueryOrdersQuery {
            txid: vec!["OA".into(), "OB".into()].into(),
            ..QueryOrdersQuery::default()
        };
        assert_eq!(
            serde_json::to_string(&query).unwrap(),
            r#"{"txid":"OA,OB"}"#
        );
    }
}
