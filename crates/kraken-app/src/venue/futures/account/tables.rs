//! Each account reply's table, read from its typed fields.

use crate::output::{OwnTable, Table, json_cell};
use kraken_rest::futures::{
    account::{
        Account, Accounts, FeeScheduleVolumes, Fills, LeveragePreferences, Notifications,
        OpenOrders, OpenPositions, PnlPreferences, UnwindQueue,
    },
    trading::OrdersStatus,
};
use serde::Serialize;

/// The account log as Kraken's CSV file.
#[derive(Serialize)]
pub(crate) struct AccountLog {
    pub(super) csv: String,
}

/// One row per balance. Matched on the account's kind, so a kind Kraken adds
/// stops this compiling instead of rendering no rows.
impl OwnTable for Accounts {
    fn table(&self) -> Table {
        let rows = self
            .accounts
            .iter()
            .flat_map(|(id, account)| account_rows(id, account))
            .collect();
        Table::records(["account_id", "type", "currency", "balance"], rows)
    }
}

/// The `type` cell is the account's wire tag.
fn account_rows(id: &str, account: &Account) -> Vec<Vec<String>> {
    let row = |kind: &str, currency: &str, balance: String| {
        vec![id.to_owned(), kind.to_owned(), currency.to_owned(), balance]
    };
    match account {
        Account::Cash(cash) => cash
            .balances
            .iter()
            .map(|(currency, amount)| row("cashAccount", currency, json_cell(amount)))
            .collect(),
        Account::Margin(margin) => margin
            .balances
            .iter()
            .map(|(currency, amount)| row("marginAccount", currency, json_cell(amount)))
            .collect(),
        Account::Flex(flex) => flex
            .currencies
            .iter()
            .map(|(currency, holding)| {
                row(
                    "multiCollateralMarginAccount",
                    currency,
                    json_cell(&holding.value),
                )
            })
            .collect(),
    }
}

impl OwnTable for OpenOrders {
    fn table(&self) -> Table {
        let rows = self
            .open_orders
            .iter()
            .map(|order| {
                vec![
                    order.order_id.clone(),
                    json_cell(&order.order_type),
                    json_cell(&order.side),
                    order.symbol.clone(),
                    json_cell(&order.status),
                ]
            })
            .collect();
        Table::records(["order_id", "orderType", "side", "symbol", "status"], rows)
    }
}

impl OwnTable for OrdersStatus {
    fn table(&self) -> Table {
        let rows = self
            .orders
            .iter()
            .map(|details| vec![details.order.order_id.clone(), json_cell(&details.status)])
            .collect();
        Table::records(["order_id", "status"], rows)
    }
}

/// `unrealizedFunding` keeps the `null` Kraken sends, as the JSON does.
impl OwnTable for OpenPositions {
    fn table(&self) -> Table {
        let rows = self
            .open_positions
            .iter()
            .map(|position| {
                vec![
                    position.symbol.clone(),
                    json_cell(&position.side),
                    json_cell(&position.size),
                    json_cell(&position.price),
                    json_cell(&position.unrealized_pnl),
                    json_cell(&position.pnl_currency),
                    position
                        .unrealized_funding
                        .map_or_else(|| "null".into(), |funding| json_cell(&funding)),
                ]
            })
            .collect();
        Table::records(
            [
                "symbol",
                "side",
                "size",
                "price",
                "unrealizedPnl",
                "pnlCurrency",
                "unrealizedFunding",
            ],
            rows,
        )
    }
}

impl OwnTable for Fills {
    fn table(&self) -> Table {
        let rows = self
            .fills
            .iter()
            .map(|fill| {
                vec![
                    fill.fill_id.clone(),
                    fill.symbol.clone(),
                    json_cell(&fill.side),
                    json_cell(&fill.size),
                    json_cell(&fill.price),
                    fill.fill_time.clone(),
                ]
            })
            .collect();
        Table::records(
            ["Fill ID", "Symbol", "OrderSide", "Size", "Price", "Time"],
            rows,
        )
    }
}

impl OwnTable for LeveragePreferences {
    fn table(&self) -> Table {
        let rows = self
            .leverage_preferences
            .iter()
            .map(|preference| {
                vec![
                    preference.symbol.clone(),
                    json_cell(&preference.max_leverage),
                ]
            })
            .collect();
        Table::records(["symbol", "maxLeverage"], rows)
    }
}

impl OwnTable for PnlPreferences {
    fn table(&self) -> Table {
        let rows = self
            .preferences
            .iter()
            .map(|preference| vec![preference.symbol.clone(), preference.pnl_currency.clone()])
            .collect();
        Table::records(["symbol", "pnlCurrency"], rows)
    }
}

impl OwnTable for Notifications {
    fn table(&self) -> Table {
        let rows = self
            .notifications
            .iter()
            .map(|notification| {
                vec![
                    json_cell(&notification.kind),
                    json_cell(&notification.priority),
                    notification.note.clone(),
                    notification.effective_time.clone(),
                ]
            })
            .collect();
        Table::records(["Type", "Priority", "Note", "Time"], rows)
    }
}

impl OwnTable for UnwindQueue {
    fn table(&self) -> Table {
        let rows = self
            .queue
            .iter()
            .map(|position| vec![position.symbol.clone(), position.percentile.to_string()])
            .collect();
        Table::records(["symbol", "percentile"], rows)
    }
}

impl OwnTable for FeeScheduleVolumes {
    fn table(&self) -> Table {
        let rows = self
            .volumes_by_fee_schedule
            .iter()
            .map(|(uid, volume)| vec![uid.clone(), json_cell(volume)])
            .collect();
        Table::records(["fee_schedule_uid", "volume"], rows)
    }
}

/// The CSV's header line and how many data rows follow; JSON carries the file.
impl OwnTable for AccountLog {
    fn table(&self) -> Table {
        let mut lines = self.csv.lines();
        let header = lines.next().unwrap_or_default().to_owned();
        let summary = match lines.count() {
            0 => "empty".to_owned(),
            rows => format!("{rows} data rows"),
        };
        Table::records(["Headers", "Rows"], vec![vec![header, summary]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_positions_table_shows_unrealized_pnl_and_no_fill_time() {
        let positions: OpenPositions = serde_json::from_value(json!({
            "openPositions": [{
                "side": "long", "symbol": "PF_XBTUSD", "price": 50000, "size": 1,
                "unrealizedPnl": 12.5, "unrealizedFunding": null,
            }],
        }))
        .unwrap();
        let table = positions.table();
        assert_eq!(table.headers[4], "unrealizedPnl");
        assert!(!table.headers.iter().any(|header| header == "fillTime"));
        assert_eq!(table.rows[0][4], "12.5");
    }

    #[test]
    fn a_flex_account_lists_each_currency_at_its_value() {
        let accounts: Accounts = serde_json::from_value(json!({
            "accounts": {
                "flex": {
                    "type": "multiCollateralMarginAccount",
                    "currencies": {
                        "USD": {"quantity": 5000, "value": 5000, "collateral": 5000, "available": 5000},
                        "XBT": {"quantity": 0.1, "value": 9000.5, "collateral": 8500, "available": 0.1},
                    },
                    "balanceValue": 0, "portfolioValue": 0, "collateralValue": 0,
                    "initialMargin": 0, "initialMarginWithOrders": 0, "maintenanceMargin": 0,
                    "pnl": 0, "unrealizedFunding": 0, "totalUnrealized": 0,
                    "totalUnrealizedAsMargin": 0, "marginEquity": 0, "availableMargin": 0,
                },
            },
        }))
        .unwrap();
        assert_eq!(
            accounts.table().rows,
            [
                ["flex", "multiCollateralMarginAccount", "USD", "5000"],
                ["flex", "multiCollateralMarginAccount", "XBT", "9000.5"],
            ]
        );
    }
}
