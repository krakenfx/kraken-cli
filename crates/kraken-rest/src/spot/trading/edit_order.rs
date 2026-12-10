use super::{OrderPrice, PlacedDescription};
use crate::{
    Id, Pair,
    spot::{Endpoint, Private, account::Order, sealed::Sealed},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize};
use serde_with::skip_serializing_none;

/// `POST /0/private/EditOrder`: cancels an order and places its replacement
/// under a new txid. Never resent after a timeout.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EditOrder {
    pub txid: Id<Order>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub volume: Option<Decimal>,
    pub price: Option<OrderPrice>,
    pub pair: Option<Pair>,
}

/// A replacement order. Kraken does not always report the original exchange ID.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderEdited {
    pub status: Option<String>,
    /// The replacement's txid.
    pub txid: Id<Order>,
    pub originaltxid: Option<Id<Order>>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub volume: Option<Decimal>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub price: Option<Decimal>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub price2: Option<Decimal>,
    pub orders_cancelled: Option<u32>,
    #[serde(default, deserialize_with = "optional_userref")]
    pub newuserref: Option<String>,
    #[serde(default, deserialize_with = "optional_userref")]
    pub olduserref: Option<String>,
    pub error_message: Option<String>,
    pub descr: PlacedDescription,
}

/// Kraken can echo the same user reference as text or as an integer.
fn optional_userref<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Number(i32),
        Text(String),
    }

    Ok(Option::<Wire>::deserialize(d)?.map(|value| match value {
        Wire::Number(number) => number.to_string(),
        Wire::Text(text) => text,
    }))
}

impl Sealed for EditOrder {}
impl Endpoint for EditOrder {
    const PATH: &'static str = "EditOrder";
    type Access = Private;
    type Response = OrderEdited;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::envelope::decode_fixture;

    #[test]
    fn an_edit_publishes_text_for_numeric_or_string_user_references() {
        let fixture = serde_json::json!({
            "txid": "ONEW", "originaltxid": "OOLD", "descr": { "order": "buy" },
            "olduserref": 42, "newuserref": "-7",
        });
        let edited: OrderEdited = serde_json::from_value(fixture).unwrap();
        assert_eq!(edited.txid.as_str(), "ONEW");
        assert_eq!(edited.olduserref.as_deref(), Some("42"));
        assert_eq!(edited.newuserref.as_deref(), Some("-7"));
        let published = serde_json::to_value(edited).unwrap();
        assert_eq!(published["olduserref"], "42");
        assert_eq!(published["newuserref"], "-7");
    }

    #[test]
    fn decodes_the_replacement() {
        let edited: OrderEdited = decode_fixture("EditOrder.json").unwrap();
        assert_eq!(edited.txid.as_str(), "OFVXHJ-KPQ3B-VS7ELA");
        assert_eq!(edited.orders_cancelled, Some(1));
        let minimal: OrderEdited = decode_fixture("EditOrder.schema-example.json").unwrap();
        assert!(minimal.originaltxid.is_none());
    }
}
