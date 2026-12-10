//! Each account reply's table, read from its typed fields.

use crate::output::{OwnTable, Table, json_cell};
use kraken_fees::{FeeRate, FeeReport, Metric, NextTier, ReachedBy};
use kraken_rest::{
    Id, KeyedRows,
    spot::{
        account::{
            Balances, ClosedOrders, ExportStatus, Fill, Level3, OpenOrders, Order, QueriedFills,
            QueriedOrders, TradesHistory,
        },
        iso_times::{OrderRows, Page, TimedRow},
    },
};
use kraken_types::time::IsoTimestamp;

impl OwnTable for kraken_fees::PaidFees<kraken_types::TxId, kraken_types::AssetCode> {
    fn table(&self) -> Table {
        let amounts =
            |fees: &std::collections::BTreeMap<kraken_types::AssetCode, kraken_fees::FeeTotal>| {
                fees.iter()
                    .map(|(currency, total)| format!("{} {currency}", total.amount()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
        let rows = self
            .orders
            .iter()
            .map(|(id, order)| {
                vec![
                    id.to_string(),
                    order.pair.clone(),
                    order.maker_volume.to_string(),
                    order.taker_volume.to_string(),
                    amounts(&order.fees),
                ]
            })
            .collect();
        let mut table = Table::records(
            ["Order", "Pair", "Maker volume", "Taker volume", "Fees paid"],
            rows,
        );
        if !self.totals.is_empty() {
            table
                .footer
                .push(format!("Totals: {}", amounts(&self.totals)));
        }
        if !self.orders_without_fills.is_empty() {
            table.footer.push(format!(
                "Orders without fills: {}",
                self.orders_without_fills
                    .iter()
                    .map(kraken_types::TxId::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        table
    }
}

impl OwnTable for Balances {
    fn table(&self) -> Table {
        let mut balances: Vec<_> = self.iter().collect();
        balances.sort_by_key(|(asset, _)| *asset);
        let rows = balances
            .into_iter()
            .map(|(asset, amount)| vec![asset.to_string(), json_cell(amount)])
            .collect();
        Table::records(["Asset", "Balance"], rows)
    }
}

impl OwnTable for OpenOrders {
    fn table(&self) -> Table {
        self.open.table()
    }
}

impl OwnTable for ClosedOrders {
    fn table(&self) -> Table {
        self.closed.table()
    }
}

impl OwnTable for TradesHistory {
    fn table(&self) -> Table {
        self.trades.table()
    }
}

impl<T: OwnTable> OwnTable for Page<'_, T> {
    fn table(&self) -> Table {
        self.rows().table()
    }
}

const ORDER_COLUMNS: [&str; 7] = ["TXID", "Status", "Side", "Pair", "Price", "Volume", "Type"];

fn order_cells(txid: &Id<Order>, order: &Order) -> Vec<String> {
    vec![
        txid.to_string(),
        json_cell(&order.status),
        json_cell(&order.descr.side),
        order.descr.pair.to_string(),
        json_cell(&order.descr.price),
        json_cell(&order.volume),
        json_cell(&order.descr.ordertype),
    ]
}

impl OwnTable for QueriedOrders {
    fn table(&self) -> Table {
        let rows = self
            .iter()
            .map(|(id, order)| order_cells(id, order))
            .collect();
        Table::records(ORDER_COLUMNS, rows)
    }
}

impl OwnTable for OrderRows<'_> {
    fn table(&self) -> Table {
        let headers = ORDER_COLUMNS.into_iter().chain([
            "Opened (UTC)",
            "Closed (UTC)",
            "Start (UTC)",
            "Expiry (UTC)",
        ]);
        let rows = self
            .iter()
            .map(|(id, entry)| {
                let order = &entry.order;
                let mut cells = order_cells(id, order.order);
                cells.extend(
                    [
                        &order.opentm_iso,
                        &order.closetm_iso,
                        &order.starttm_iso,
                        &order.expiretm_iso,
                    ]
                    .map(|time| iso_cell(time.as_ref())),
                );
                cells
            })
            .collect();
        Table::records(headers, rows)
    }
}

const FILL_COLUMNS: [&str; 6] = ["TXID", "Pair", "Side", "Price", "Volume", "Cost"];

fn fill_cells(txid: &Id<Fill>, fill: &Fill) -> Vec<String> {
    vec![
        txid.to_string(),
        fill.pair.to_string(),
        json_cell(&fill.side),
        json_cell(&fill.price),
        json_cell(&fill.vol),
        json_cell(&fill.cost),
    ]
}

impl OwnTable for QueriedFills {
    fn table(&self) -> Table {
        let rows = self.iter().map(|(id, fill)| fill_cells(id, fill)).collect();
        Table::records(FILL_COLUMNS, rows)
    }
}

impl OwnTable for KeyedRows<&Id<Fill>, TimedRow<'_, Fill>> {
    fn table(&self) -> Table {
        let rows = self
            .iter()
            .map(|(id, fill)| {
                let mut cells = fill_cells(id, fill.row);
                cells.push(iso_cell(fill.time_iso.as_ref()));
                cells
            })
            .collect();
        Table::records(FILL_COLUMNS.into_iter().chain(["Time (UTC)"]), rows)
    }
}

fn iso_cell(time: Option<&IsoTimestamp>) -> String {
    time.map_or("-", IsoTimestamp::as_str).to_owned()
}

impl OwnTable for kraken_types::level3::Book {
    fn table(&self) -> Table {
        Table::see_json("L3 orderbook")
    }
}

impl OwnTable for Level3 {
    fn table(&self) -> Table {
        Table::see_json("L3 orderbook")
    }
}

impl OwnTable for ExportStatus {
    fn table(&self) -> Table {
        let rows = self
            .iter()
            .map(|report| {
                vec![
                    report.id.clone(),
                    report.report.clone(),
                    report.format.clone(),
                    json_cell(&report.status),
                    json_cell(&report.createdtm),
                ]
            })
            .collect();
        Table::records(["ID", "Report", "Format", "Status", "Created"], rows)
    }
}

impl OwnTable for kraken_fees::SpendQuote {
    fn table(&self) -> Table {
        Table::key_value(
            std::iter::once(("Buy volume", self.volume.to_string()))
                .chain(crate::output::cost_rows(&self.cost)),
        )
    }
}

/// One row per pair; the account-wide facts (volume, tier inputs, `as_of`)
/// ride the footer.
impl OwnTable for FeeReport {
    fn table(&self) -> Table {
        let currency = self.volume_30d().currency();
        let rows = self
            .pairs()
            .iter()
            .map(|pair| {
                let (next_rates, next_needs) = next_tier_cells(pair.next_tier());
                vec![
                    pair.pair().to_owned(),
                    percent(pair.fees().maker()),
                    percent(pair.fees().taker()),
                    next_rates,
                    next_needs,
                ]
            })
            .collect();
        let inputs = self.tier_inputs();
        let mut table = Table::records(
            [
                "Pair".to_owned(),
                "Maker".to_owned(),
                "Taker".to_owned(),
                "Next tier (maker / taker)".to_owned(),
                format!("Next tier needs any of ({currency})"),
            ],
            rows,
        );
        table.footer = vec![
            format!("30-day volume: {} {currency}", self.volume_30d().amount()),
            format!(
                "Tier inputs ({currency}): {}",
                Metric::ALL
                    .map(|metric| format!("{} {}", metric.label(), inputs.value(metric)))
                    .join(", ")
            ),
            format!("As of {}", self.as_of().to_rfc3339()),
        ];
        if let Some(volume) = self.volume() {
            table.footer.push(format!("Buy volume: {volume}"));
        }
        if let Some(cost) = self.cost() {
            table.footer.extend(
                crate::output::cost_rows(cost)
                    .into_iter()
                    .map(|(label, value)| format!("{label}: {value}")),
            );
        }
        table
    }
}

/// Kraken's scale, as the JSON publishes it: `0.2000%`.
fn percent(rate: FeeRate) -> String {
    format!("{}%", rate.percent())
}

/// Remaining amounts round up to whole units, so a cell never understates them.
fn next_tier_cells(next: &NextTier) -> (String, String) {
    match next {
        NextTier::Top => ("top tier".into(), "-".into()),
        NextTier::NotReported(_) => ("not reported".into(), "-".into()),
        NextTier::Next { fees, reached_by } => {
            let rates = format!("{} / {}", percent(fees.maker()), percent(fees.taker()));
            let needs = match reached_by {
                ReachedBy::NotReported(_) => "not reported".to_owned(),
                ReachedBy::Listed(distances) => distances
                    .iter()
                    .map(|distance| {
                        format!(
                            "{} +{}",
                            distance.metric().label(),
                            distance.remaining().ceil()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; "),
            };
            (rates, needs)
        }
    }
}
