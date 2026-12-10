//! Spot paper results as tables and JSON. Every payload names the ledger that
//! answered, so a live workspace's reads can never pass for paper.

use crate::{
    errors::Result,
    output::{CommandOutput, fixed, rounded, signed_or_sub_resolution},
};
use chrono::{DateTime, Utc};
use kraken_paper::{
    FillId, OrderId, OrderSide, Rate,
    spot::{BALANCE_DUST, FeeRates, FillSource, History, PaperOrder, PaperOrderType, Status},
};
use kraken_workspace::receipt::TradeMode;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value;

const EMPTY: &str = "—";

/// A payload with its ledger's `mode` after the body's own fields.
#[derive(Serialize)]
struct Tagged<T> {
    #[serde(flatten)]
    body: T,
    mode: TradeMode,
}

fn payload(body: impl Serialize, source: FillSource) -> Result<Value> {
    Ok(serde_json::to_value(Tagged {
        body,
        mode: source.into(),
    })?)
}

/// The header marker and `Mode` row this ledger's tables carry.
///
/// Derived from the fill source rather than patched in afterwards: a live
/// workspace shares these renderers, and a real venue order printed under
/// `[PAPER]` is the worst mislabel this CLI can produce.
fn marker(source: FillSource) -> &'static str {
    crate::output::mode_marker(source.into())
}

fn mode_label(source: FillSource) -> &'static str {
    crate::output::mode_label(source.into())
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum RowStatus {
    Filled,
    Cancelled,
}

#[derive(Serialize)]
struct OpenOrders<'a> {
    open_orders: Vec<OpenOrder<'a>>,
    count: usize,
}

#[derive(Serialize)]
struct OpenOrder<'a> {
    order_id: &'a OrderId,
    order_type: PaperOrderType,
    id: &'a OrderId,
    pair: &'a str,
    side: OrderSide,
    #[serde(rename = "type")]
    legacy_type: PaperOrderType,
    volume: Decimal,
    price: Decimal,
    reserved_amount: Decimal,
    reserved_asset: &'a str,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct Ledger<'a> {
    trades: Vec<FilledRow<'a>>,
    cancelled: Vec<CancelledRow<'a>>,
    filled_count: usize,
    cancelled_count: usize,
}

#[derive(Serialize)]
struct FilledRow<'a> {
    id: &'a FillId,
    order_id: &'a OrderId,
    status: RowStatus,
    pair: &'a str,
    side: OrderSide,
    volume: Decimal,
    price: Decimal,
    fee: Decimal,
    cost: Decimal,
    time: DateTime<Utc>,
}

#[derive(Serialize)]
struct CancelledRow<'a> {
    id: &'a OrderId,
    status: RowStatus,
    pair: &'a str,
    side: OrderSide,
    volume: Decimal,
    price: Decimal,
    time: DateTime<Utc>,
}

#[derive(Serialize)]
struct Valued<'a> {
    starting_balance: Decimal,
    starting_currency: &'a str,
    current_value: Decimal,
    unrealized_pnl: Decimal,
    unrealized_pnl_pct: Decimal,
    valuation_complete: bool,
    #[serde(flatten)]
    fees: FeeRates,
    slippage_rate: Rate,
    total_trades: usize,
    open_orders: usize,
}

pub(super) fn open_orders(orders: &[PaperOrder], source: FillSource) -> Result<CommandOutput> {
    let headers = vec![
        format!("{} Order ID", marker(source)),
        "Pair".into(),
        "OrderSide".into(),
        "Type".into(),
        "Volume".into(),
        "Price".into(),
        "Reserved".into(),
        "Created".into(),
    ];
    let rows: Vec<Vec<String>> = if orders.is_empty() {
        let mut row = vec![EMPTY.to_string(); 8];
        row[1] = "No open orders".into();
        vec![row]
    } else {
        orders
            .iter()
            .map(|o| {
                vec![
                    o.id.to_string(),
                    o.pair.clone(),
                    format!("{}", o.side),
                    format!("{}", o.order_type),
                    fixed(o.volume, 8),
                    fixed(o.price, 2),
                    // The workspace's own commitment either way — the simulator
                    // debits it, the mirror books it from the resting order's
                    // notional. Kraken's separate hold against the account is
                    // not this figure and is not knowable here; `backing` is
                    // where the account-wide picture is reported.
                    format!("{} {}", fixed(o.reserved_amount, 8), o.reserved_asset),
                    kraken_recording::format_instant(o.created_at),
                ]
            })
            .collect()
    };
    let body = OpenOrders {
        open_orders: orders
            .iter()
            .map(|o| OpenOrder {
                order_id: &o.id,
                legacy_type: o.order_type,
                id: &o.id,
                pair: &o.pair,
                side: o.side,
                order_type: o.order_type,
                volume: o.volume,
                price: o.price,
                reserved_amount: o.reserved_amount,
                reserved_asset: &o.reserved_asset,
                created_at: o.created_at,
            })
            .collect(),
        count: orders.len(),
    };
    Ok(CommandOutput::records(
        payload(body, source)?,
        headers,
        rows,
    ))
}

pub(super) fn history(history: &History, source: FillSource) -> Result<CommandOutput> {
    let headers = vec![
        format!("{} ID", marker(source)),
        "Order ID".into(),
        "Status".into(),
        "Pair".into(),
        "OrderSide".into(),
        "Volume".into(),
        "Price".into(),
        "Fee".into(),
        "Cost".into(),
        "Time".into(),
    ];
    let mut rows: Vec<Vec<String>> = Vec::new();
    for t in &history.trades {
        rows.push(vec![
            t.id.to_string(),
            t.order_id.to_string(),
            "Filled".into(),
            t.pair.clone(),
            format!("{}", t.side),
            fixed(t.volume, 8),
            fixed(t.price, 2),
            fixed(t.fee, 4),
            fixed(t.cost, 2),
            kraken_recording::format_instant(t.filled_at),
        ]);
    }
    for o in &history.cancelled {
        rows.push(vec![
            o.id.to_string(),
            EMPTY.into(),
            "Cancelled".into(),
            o.pair.clone(),
            format!("{}", o.side),
            fixed(o.volume, 8),
            fixed(o.price, 2),
            EMPTY.into(),
            EMPTY.into(),
            kraken_recording::format_instant(o.created_at),
        ]);
    }
    if rows.is_empty() {
        let mut row = vec![EMPTY.to_string(); 10];
        row[2] = "No history yet".into();
        rows.push(row);
    }
    let body = Ledger {
        trades: history
            .trades
            .iter()
            .map(|t| FilledRow {
                id: &t.id,
                order_id: &t.order_id,
                status: RowStatus::Filled,
                pair: &t.pair,
                side: t.side,
                volume: t.volume,
                price: t.price,
                fee: t.fee,
                cost: t.cost,
                time: t.filled_at,
            })
            .collect(),
        cancelled: history
            .cancelled
            .iter()
            .map(|o| CancelledRow {
                id: &o.id,
                status: RowStatus::Cancelled,
                pair: &o.pair,
                side: o.side,
                volume: o.volume,
                price: o.price,
                time: o.created_at,
            })
            .collect(),
        filled_count: history.trades.len(),
        cancelled_count: history.cancelled.len(),
    };
    Ok(CommandOutput::records(
        payload(body, source)?,
        headers,
        rows,
    ))
}

pub(crate) fn status(status: &Status, source: FillSource) -> Result<CommandOutput> {
    let Status {
        state,
        valuation,
        pnl,
    } = status;
    let sc = &state.starting_currency();
    let complete = valuation.is_complete();
    let partial_marker = if complete { "" } else { " (partial)" };
    let opening = match source {
        FillSource::Simulated => "Starting Balance",
        // Not a balance the venue holds: it is what this workspace claims of
        // the account, and every P&L below is measured against it.
        FillSource::Venue => "Allocation",
    };
    let mut pairs = vec![
        ("Mode".into(), mode_label(source).into()),
        (
            opening.into(),
            format!("{:.2} {sc}", rounded(state.starting_balance(), 2)),
        ),
        (
            "Current Value".into(),
            format!("{:.2} {sc}{partial_marker}", rounded(valuation.value, 2)),
        ),
        (
            "Unrealized P&L".into(),
            format!(
                "{} {sc} ({}%){partial_marker}",
                signed_or_sub_resolution(pnl.amount, 2),
                signed_or_sub_resolution(pnl.pct, 2)
            ),
        ),
    ];
    // The fee and slippage rates are the simulator's fill model. A live ledger's
    // fills carry the venue's own fee, so printing the contract's rates there
    // would read as a promise about real executions.
    match source {
        FillSource::Simulated => pairs.extend([
            (
                "Maker Fee Rate".to_string(),
                format!("{:.2}%", rounded(state.fees().maker().percent(), 2)),
            ),
            (
                "Taker Fee Rate".to_string(),
                format!("{:.2}%", rounded(state.fees().taker().percent(), 2)),
            ),
            (
                "Slippage Rate".to_string(),
                format!("{:.2}%", rounded(state.slippage_rate().percent(), 2)),
            ),
        ]),
        FillSource::Venue => pairs.push((
            "Fees".to_string(),
            "Kraken's own, charged per fill".to_string(),
        )),
    }
    pairs.extend([
        (
            "Total Trades".into(),
            state.filled_trades().len().to_string(),
        ),
        ("Open Orders".into(), state.open_orders().len().to_string()),
        (
            "Assets Held".into(),
            state
                .balances()
                .iter()
                .filter(|&(_, &v)| v > BALANCE_DUST)
                .count()
                .to_string(),
        ),
    ]);
    let body = Valued {
        starting_balance: state.starting_balance(),
        starting_currency: sc,
        current_value: valuation.value,
        unrealized_pnl: pnl.amount,
        unrealized_pnl_pct: pnl.pct,
        valuation_complete: complete,
        fees: state.fees(),
        slippage_rate: state.slippage_rate(),
        total_trades: state.filled_trades().len(),
        open_orders: state.open_orders().len(),
    };
    Ok(CommandOutput::key_value(pairs, payload(body, source)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{assert_output_schema, resting_spot_order};

    #[test]
    fn open_orders_keep_the_rows_identity_and_legacy_keys() {
        let resting = resting_spot_order();
        for source in [FillSource::Simulated, FillSource::Venue] {
            let orders = open_orders(std::slice::from_ref(&resting), source).unwrap();
            assert_output_schema("kraken_open_orders", &orders.data);
            if source == FillSource::Simulated {
                assert_output_schema("kraken_paper_orders", &orders.data);
            }
            let row = &orders.data["open_orders"][0];
            assert_eq!(row["id"], "PAPER-00001");
            assert_eq!(row["order_id"], row["id"]);
            assert_eq!(row["type"], "limit");
            assert_eq!(row["order_type"], row["type"]);
        }
    }

    /// A real venue order must never render under a `[PAPER]` header. The
    /// renderers a live workspace shares are the ones that used to hardcode it,
    /// so pin that every label the fill source drives moves together.
    #[test]
    fn a_venue_ledger_never_labels_itself_as_paper() {
        for (source, expected) in [
            (FillSource::Simulated, "[PAPER]"),
            (FillSource::Venue, "[LIVE]"),
        ] {
            assert_eq!(marker(source), expected);
            assert!(
                mode_label(source).starts_with(expected),
                "the Mode row and the header marker must agree: {}",
                mode_label(source)
            );
        }
        let live = open_orders(&[], FillSource::Venue).unwrap();
        assert_eq!(
            live.data["mode"],
            serde_json::json!("live"),
            "the JSON payload cannot report a venue read as paper"
        );
    }
}
