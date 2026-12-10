//! The subaccount list's table, read from its typed fields.

use crate::output::{OwnTable, Table};
use kraken_rest::futures::account::Subaccounts;

/// `fullName` keeps the `null` Kraken sends, as the JSON does.
impl OwnTable for Subaccounts {
    fn table(&self) -> Table {
        let rows = self
            .subaccounts
            .iter()
            .map(|subaccount| {
                vec![
                    subaccount.account_uid.clone(),
                    subaccount.email.clone(),
                    subaccount
                        .full_name
                        .clone()
                        .unwrap_or_else(|| "null".into()),
                ]
            })
            .collect();
        Table::records(["accountUid", "email", "fullName"], rows)
    }
}
