//! Order entry: place, batch, amend, edit, cancel. Every request here moves or
//! withdraws real orders, so a lost reply is resent only when the request
//! provably never left (see [`Delivery::AtMostOnce`](crate::Delivery)).

mod add_order;
mod add_order_batch;
mod amend_order;
mod cancel;
mod edit_order;

use crate::{Id, spot::account::Order};
pub use add_order::{
    AddOrder, CloseOrder, CloseOrderKind, OrderAdded, OrderKind, PlacedDescription,
};
pub use add_order_batch::{AddOrderBatch, BatchClose, BatchOrder, BatchOrderResult, BatchPlaced};
pub use amend_order::{AmendOrder, OrderAmended};
pub use cancel::{
    CancelAll, CancelAllOrdersAfter, CancelOrder, CancelOrderBatch, Cancelled, DeadManSwitch,
};
pub use edit_order::{EditOrder, OrderEdited};
use serde::{Deserialize, Serialize, Serializer};
use std::fmt;

/// A price as Kraken accepts it on an order: absolute (`50000.5`), relative to
/// the last trade (`+10`, `-5`), or as a percentage of it (`+1.5%`). Built only
/// from a typed [`kraken_types::trade::Price`], so it is always one of those
/// forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderPrice(String);

impl OrderPrice {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<kraken_types::trade::Price> for OrderPrice {
    fn from(price: kraken_types::trade::Price) -> Self {
        Self(price.to_rest_form())
    }
}

impl fmt::Display for OrderPrice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for OrderPrice {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

/// The caller's own label on an order: a numeric group tag or a unique client
/// order id, never both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderTag {
    UserRef(i32),
    ClientOrderId(String),
}

/// Which order a modification names: Kraken's txid or the caller's client id.
/// Flattened into the request as the one field it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum OrderRef {
    #[serde(rename = "txid")]
    Txid(Id<Order>),
    #[serde(rename = "cl_ord_id")]
    ClientOrderId(String),
}

/// Time-in-force on a new order. Kraken's request side takes it in capitals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PlacementTimeInForce {
    Gtc,
    Ioc,
    Gtd,
    Fok,
}

impl From<kraken_types::trade::TimeInForce> for PlacementTimeInForce {
    fn from(tif: kraken_types::trade::TimeInForce) -> Self {
        use kraken_types::trade::TimeInForce;
        match tif {
            TimeInForce::Gtc => Self::Gtc,
            TimeInForce::Ioc => Self::Ioc,
            TimeInForce::Gtd => Self::Gtd,
            TimeInForce::Fok => Self::Fok,
        }
    }
}

/// Self-trade prevention: which side of a crossing pair of own orders goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelfTradePrevention {
    CancelNewest,
    CancelOldest,
    CancelBoth,
}

impl From<kraken_types::trade::StpType> for SelfTradePrevention {
    fn from(stp: kraken_types::trade::StpType) -> Self {
        use kraken_types::trade::StpType;
        match stp {
            StpType::CancelNewest => Self::CancelNewest,
            StpType::CancelOldest => Self::CancelOldest,
            StpType::CancelBoth => Self::CancelBoth,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_types::trade::{Price, PriceUnit};
    use rust_decimal_macros::dec;

    #[test]
    fn a_price_is_sent_in_its_rest_form() {
        for (price, wire) in [
            (Price::Absolute(dec!(50000.5)), "50000.5"),
            (
                Price::Offset {
                    unit: PriceUnit::Quote,
                    value: dec!(10),
                },
                "+10",
            ),
            (
                Price::Offset {
                    unit: PriceUnit::Percent,
                    value: dec!(-1.5),
                },
                "-1.5%",
            ),
        ] {
            assert_eq!(
                serde_json::to_string(&OrderPrice::from(price)).unwrap(),
                format!("{wire:?}")
            );
        }
    }
}
