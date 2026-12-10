//! The transfer list and its table.

use crate::output::{OwnTable, Table, json_field};
use serde::Serialize;

/// Kraken describes no schema for this reply, so it is published as sent and
/// its table reads keys by name, each column named after its key.
#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct Transfers(pub(super) serde_json::Value);

impl OwnTable for Transfers {
    fn table(&self) -> Table {
        const COLUMNS: [&str; 7] = ["id", "date", "from", "to", "asset", "amount", "status"];
        let rows = self
            .0
            .get("transfers")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .map(|transfer| {
                COLUMNS
                    .iter()
                    .map(|column| json_field(transfer, column))
                    .collect()
            })
            .collect();
        Table::records(COLUMNS, rows)
    }
}
