//! What an order placement publishes, and its table.

use crate::output::{OwnTable, Table, json_cell};
use kraken_rest::futures::{
    OrderPlacementStatus, Outcome, Reply,
    trading::{SendStatus, Sent},
};
use serde::{Serialize, Serializer};

/// `futures order buy/sell`'s whole output: the placed order's id, the reply's
/// outcome and the placement status.
#[derive(Serialize)]
pub(crate) struct OrderReceipt {
    #[serde(serialize_with = "dash_when_absent")]
    order_id: Option<String>,
    #[serde(serialize_with = "dash_when_absent")]
    result: Option<Outcome>,
    status: OrderPlacementStatus,
}

impl From<Reply<Sent>> for OrderReceipt {
    fn from(reply: Reply<Sent>) -> Self {
        let SendStatus {
            order_id, status, ..
        } = reply.body.send_status;
        Self {
            order_id,
            result: reply.result,
            status,
        }
    }
}

/// Published contract: the JSON prints `-` for an absent value, as the table
/// does.
fn dash_when_absent<T: Serialize, S: Serializer>(
    value: &Option<T>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => value.serialize(s),
        None => s.serialize_str("-"),
    }
}

impl OwnTable for OrderReceipt {
    fn table(&self) -> Table {
        Table::records(
            ["order_id", "Result", "Status"],
            vec![vec![
                json_cell(&self.order_id),
                json_cell(&self.result),
                json_cell(&self.status),
            ]],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_receipt_without_an_order_id_publishes_a_dash() {
        let sent: Reply<Sent> = serde_json::from_value(json!({
            "result": "success",
            "sendStatus": {"status": "insufficientAvailableFunds"},
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(OrderReceipt::from(sent)).unwrap(),
            json!({"order_id": "-", "result": "success", "status": "insufficientAvailableFunds"})
        );
    }
}
