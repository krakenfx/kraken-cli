use crate::{
    Delivery, Pair,
    spot::{Endpoint, Private, sealed::Sealed},
};
use kraken_types::TxId;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

/// `POST /0/private/Level3`: the order-by-order book. Signed because Kraken
/// grants it per key.
#[skip_serializing_none]
#[derive(Debug, Clone, Serialize)]
pub struct Level3Query {
    pub pair: Pair,
    /// Orders per side; 0 for the whole book.
    pub depth: Option<u32>,
}

/// Published as sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level3 {
    pub pair: Pair,
    pub bids: Vec<Level3Order>,
    pub asks: Vec<Level3Order>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level3Order {
    #[serde(with = "crate::decimal::string")]
    pub price: Decimal,
    #[serde(with = "crate::decimal::string")]
    pub qty: Decimal,
    pub order_id: TxId,
    /// Nanoseconds; above 2^53, so never through an f64.
    pub timestamp: u64,
}

impl From<Level3> for kraken_types::level3::Book {
    fn from(book: Level3) -> Self {
        Self {
            pair: book.pair,
            bids: book.bids.into_iter().map(Into::into).collect(),
            asks: book.asks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Level3Order> for kraken_types::level3::Order {
    fn from(order: Level3Order) -> Self {
        Self {
            price: order.price,
            qty: order.qty,
            order_id: order.order_id,
            timestamp: order.timestamp,
        }
    }
}

impl Sealed for Level3Query {}
impl Endpoint for Level3Query {
    const PATH: &'static str = "Level3";
    type Access = Private;
    type Response = Level3;

    fn delivery(&self) -> Delivery {
        Delivery::Retryable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::envelope::decode_fixture;

    #[test]
    fn nanosecond_timestamps_stay_exact() {
        let book: Level3 = decode_fixture("Level3.json").unwrap();
        assert_eq!(book.asks[1].timestamp, 1765622021013826600);
        let output = serde_json::to_value(kraken_types::level3::Book::from(book)).unwrap();
        assert_eq!(output["asks"][1]["timestamp"], "1765622021013826600");
        assert_eq!(output["bids"][0]["timestamp"], "1765622008594292000");
    }

    #[test]
    fn the_book_preserves_venue_spellings() {
        let wire = serde_json::json!({
            "pair": "AAPLx/uSd",
            "bids": [{"price":"1","qty":"2","order_id":"opaque:Ab/09","timestamp":7}],
            "asks": []
        });
        let book: Level3 = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&book).unwrap(), wire);
        let published = kraken_types::level3::Book::from(book);
        assert_eq!(published.pair.as_str(), "AAPLx/uSd");
        assert_eq!(published.bids[0].order_id.as_str(), "opaque:Ab/09");
    }
}
