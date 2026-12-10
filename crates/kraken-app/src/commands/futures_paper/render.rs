//! Futures paper results as tables and JSON.

use crate::output::CommandOutput;
use kraken_paper::{
    OrderSide,
    futures::{
        Fill, HistoryEvent, Order, OrderStatus,
        account::{AccountTerms, Balance, Freshness, Positions, Status},
        trade::{BatchOrderResult, BatchOutcome, OrderPlacement},
        types::{Leverage, Perpetual},
    },
};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const MODE: &str = "[FUTURES PAPER] Simulated Trading";
const EMPTY: &str = "—";

/// Tags a successful result; error envelopes carry no mode.
fn fp_json(mut data: Value) -> Value {
    if let Some(obj) = data.as_object_mut() {
        obj.insert("mode".to_string(), json!("futures_paper"));
    }
    data
}

fn mode_row() -> (String, String) {
    ("Mode".into(), MODE.into())
}

/// Appends when the read was last priced, and the symbols it could not
/// price; those are absent when all priced.
fn with_freshness(mut body: Value, freshness: &Freshness) -> Value {
    body["last_reconciled_at"] = json!(freshness.last_reconciled_at);
    if !freshness.unpriced_symbols.is_empty() {
        body["unpriced_symbols"] = json!(freshness.unpriced_symbols);
    }
    body
}

fn unpriced_row(freshness: &Freshness) -> Option<(String, String)> {
    let unpriced = &freshness.unpriced_symbols;
    (!unpriced.is_empty()).then(|| {
        let names: Vec<&str> = unpriced.iter().map(Perpetual::as_str).collect();
        ("Unpriced Symbols".into(), names.join(", "))
    })
}

fn price_cell(price: Option<Decimal>) -> String {
    price
        .map(|p| format!("{p:.2}"))
        .unwrap_or_else(|| EMPTY.into())
}

fn or_empty(cell: Option<impl ToString>) -> String {
    cell.map(|c| c.to_string()).unwrap_or_else(|| EMPTY.into())
}

fn fee_pct(terms: &AccountTerms) -> String {
    format!("{:.4}%", terms.fee_rate().percent())
}

pub(super) fn terms(action: &str, label: &str, terms: &AccountTerms) -> CommandOutput {
    CommandOutput::key_value(
        vec![
            mode_row(),
            ("Action".into(), label.into()),
            (
                "Starting Collateral".into(),
                format!("{:.2} {}", terms.collateral(), terms.currency()),
            ),
            ("Fee Rate".into(), fee_pct(terms)),
        ],
        fp_json(json!({
            "action": action,
            "starting_collateral": terms.collateral(),
            "currency": terms.currency(),
            "fee_rate": terms.fee_rate().get(),
        })),
    )
}

pub(super) fn balance(b: &Balance) -> CommandOutput {
    let mut rows = vec![
        mode_row(),
        (
            "Collateral".into(),
            format!("{:.2} {}", b.collateral, b.currency),
        ),
        ("Unrealized PnL".into(), format!("{:+.2}", b.unrealized_pnl)),
        ("Used Margin".into(), format!("{:.2}", b.used_margin)),
        (
            "Available Margin".into(),
            format!("{:.2}", b.available_margin),
        ),
        ("Open Orders".into(), b.open_orders.to_string()),
        ("Positions".into(), b.positions.to_string()),
    ];
    rows.extend(unpriced_row(&b.freshness));
    CommandOutput::key_value(
        rows,
        fp_json(with_freshness(
            json!({
                "collateral": b.collateral,
                "currency": b.currency,
                "unrealized_pnl": b.unrealized_pnl,
                "used_margin": b.used_margin,
                "available_margin": b.available_margin,
                "open_orders": b.open_orders,
                "positions": b.positions,
            }),
            &b.freshness,
        )),
    )
}

pub(super) fn status(s: &Status) -> CommandOutput {
    let mut rows = vec![
        mode_row(),
        (
            "Starting Collateral".into(),
            format!("{:.2} {}", s.starting_collateral, s.balance.currency),
        ),
        (
            "Current Collateral".into(),
            format!("{:.2} {}", s.balance.collateral, s.balance.currency),
        ),
        (
            "Equity".into(),
            format!("{:.2} {}", s.equity, s.balance.currency),
        ),
        (
            "P&L".into(),
            format!("{:+.2} ({:+.2}%)", s.pnl.amount, s.pnl.pct),
        ),
        ("Total Fills".into(), s.total_fills.to_string()),
        ("Open Orders".into(), s.balance.open_orders.to_string()),
        ("Positions".into(), s.balance.positions.to_string()),
    ];
    rows.extend(unpriced_row(&s.balance.freshness));
    CommandOutput::key_value(
        rows,
        fp_json(with_freshness(
            json!({
                "starting_collateral": s.starting_collateral,
                "collateral": s.balance.collateral,
                "equity": s.equity,
                "unrealized_pnl": s.balance.unrealized_pnl,
                "pnl": s.pnl.amount,
                "pnl_pct": s.pnl.pct,
                "currency": s.balance.currency,
                "total_fills": s.total_fills,
                "open_orders": s.balance.open_orders,
                "positions": s.balance.positions,
            }),
            &s.balance.freshness,
        )),
    )
}

pub(super) fn placement(
    symbol: &Perpetual,
    side: OrderSide,
    placed: &OrderPlacement,
) -> CommandOutput {
    let mut rows = vec![
        mode_row(),
        ("Order ID".into(), placed.order_id.to_string()),
        ("Symbol".into(), symbol.to_string()),
        ("Side".into(), side.to_string()),
        ("Status".into(), placed.status.to_string()),
    ];
    if let Some(message) = &placed.message {
        rows.push(("Info".into(), message.clone()));
    }
    for fill in &placed.fills {
        rows.push((
            "Fill".into(),
            format!(
                "{:.8} @ {:.2} (fee: {:.4})",
                fill.size, fill.price, fill.fee
            ),
        ));
    }
    let fills: Vec<Value> = placed
        .fills
        .iter()
        .map(|f| {
            json!({
                "fill_id": f.id,
                "side": f.side.to_string(),
                "size": f.size,
                "price": f.price,
                "fee": f.fee,
                "realized_pnl": f.realized_pnl,
            })
        })
        .collect();
    CommandOutput::key_value(
        rows,
        fp_json(json!({
            "action": "order_placed",
            "order_id": placed.order_id,
            "symbol": symbol,
            "side": side.to_string(),
            "status": placed.status.to_string(),
            "fills": fills,
            "message": placed.message,
        })),
    )
}

/// A triggered order placed without a price has only its stop price and
/// trigger, so both are shown; without them the order read as priceless.
pub(super) fn open_orders(orders: &[Order]) -> CommandOutput {
    let headers: Vec<String> = [
        "[FP] Order ID",
        "Symbol",
        "Side",
        "Type",
        "Size",
        "Price",
        "Stop Price",
        "Trigger",
        "Status",
        "Client ID",
    ]
    .map(String::from)
    .to_vec();
    let rows: Vec<Vec<String>> = if orders.is_empty() {
        vec![vec![EMPTY.into(); headers.len()]]
    } else {
        orders
            .iter()
            .map(|o| {
                vec![
                    o.id.to_string(),
                    o.symbol.to_string(),
                    o.side.to_string(),
                    o.order_type.to_string(),
                    format!("{:.8}", o.size),
                    price_cell(o.price),
                    price_cell(o.stop_price),
                    or_empty(o.trigger_signal),
                    OrderStatus::Open.to_string(),
                    or_empty(o.client_order_id.as_ref()),
                ]
            })
            .collect()
    };
    let json_orders: Vec<Value> = orders
        .iter()
        .map(|o| {
            json!({
                "id": o.id,
                "order_id": o.id,
                "order_type": o.order_type,
                "symbol": o.symbol,
                "side": o.side.to_string(),
                "type": o.order_type.to_string(),
                "size": o.size,
                "price": o.price,
                "stop_price": o.stop_price,
                "trigger_signal": o.trigger_signal.map(|t| t.to_string()),
                "status": OrderStatus::Open.to_string(),
                "client_order_id": o.client_order_id,
                "reduce_only": o.reduce_only,
                "leverage": o.leverage.get(),
            })
        })
        .collect();
    CommandOutput::records(
        fp_json(json!({ "open_orders": json_orders, "count": orders.len() })),
        headers,
        rows,
    )
}

pub(super) fn order_status(order: &Order) -> CommandOutput {
    CommandOutput::key_value(
        vec![
            mode_row(),
            ("Order ID".into(), order.id.to_string()),
            ("Symbol".into(), order.symbol.to_string()),
            ("Side".into(), order.side.to_string()),
            ("Type".into(), order.order_type.to_string()),
            ("Size".into(), format!("{:.8}", order.size)),
            ("Price".into(), price_cell(order.price)),
            ("Stop Price".into(), price_cell(order.stop_price)),
            ("Trigger Signal".into(), or_empty(order.trigger_signal)),
            ("Status".into(), OrderStatus::Open.to_string()),
            (
                "Client Order ID".into(),
                or_empty(order.client_order_id.as_ref()),
            ),
            ("Leverage".into(), format!("{:.1}x", order.leverage)),
            ("Reduce Only".into(), order.reduce_only.to_string()),
        ],
        fp_json(json!({
            "order_id": order.id,
            "symbol": order.symbol,
            "side": order.side.to_string(),
            "type": order.order_type.to_string(),
            "order_type": order.order_type,
            "size": order.size,
            "price": order.price,
            "stop_price": order.stop_price,
            "trigger_signal": order.trigger_signal.map(|t| t.to_string()),
            "status": OrderStatus::Open.to_string(),
            "client_order_id": order.client_order_id,
            "leverage": order.leverage.get(),
            "reduce_only": order.reduce_only,
        })),
    )
}

pub(super) fn amended(order: &Order) -> CommandOutput {
    CommandOutput::key_value(
        vec![
            mode_row(),
            ("Action".into(), "Order edited".into()),
            ("Order ID".into(), order.id.to_string()),
        ],
        fp_json(json!({ "action": "order_edited", "order_id": order.id })),
    )
}

pub(super) fn cancelled(order: &Order) -> CommandOutput {
    CommandOutput::key_value(
        vec![
            mode_row(),
            ("Action".into(), "Order cancelled".into()),
            ("Order ID".into(), order.id.to_string()),
            ("Symbol".into(), order.symbol.to_string()),
        ],
        fp_json(json!({
            "action": "order_cancelled",
            "order_id": order.id,
            "symbol": order.symbol,
        })),
    )
}

pub(super) fn cancelled_all(orders: &[Order]) -> CommandOutput {
    CommandOutput::key_value(
        vec![
            mode_row(),
            ("Action".into(), "Orders cancelled".into()),
            ("Cancelled".into(), orders.len().to_string()),
        ],
        fp_json(json!({
            "action": "all_orders_cancelled",
            "cancelled_count": orders.len(),
        })),
    )
}

pub(super) fn batch(results: &[BatchOrderResult]) -> CommandOutput {
    let cells = |r: &BatchOrderResult| match &r.outcome {
        BatchOutcome::Placed(id) => (true, Some(id.to_string()), None),
        BatchOutcome::Unfilled {
            order_id,
            status,
            message,
        } => (
            false,
            Some(order_id.to_string()),
            Some(message.clone().unwrap_or_else(|| status.to_string())),
        ),
        BatchOutcome::Rejected(err) => (false, None, Some(err.to_string())),
        BatchOutcome::NoMarketData => (
            false,
            None,
            Some(format!("No market data for {}", r.symbol)),
        ),
    };
    let mut json_results = Vec::with_capacity(results.len());
    let mut rows = Vec::with_capacity(results.len());
    for result in results {
        let (success, order_id, error) = cells(result);
        json_results.push(json!({
            "symbol": result.symbol,
            "success": success,
            "order_id": order_id,
            "error": error,
        }));
        rows.push(vec![
            result.symbol.to_string(),
            success.to_string(),
            or_empty(order_id),
            or_empty(error),
        ]);
    }
    CommandOutput::records(
        fp_json(json!({ "results": json_results })),
        ["Symbol", "Success", "Order ID", "Error"]
            .map(String::from)
            .to_vec(),
        rows,
    )
}

pub(super) fn positions(view: &Positions) -> CommandOutput {
    let headers: Vec<String> = [
        "[FP] Symbol",
        "Side",
        "Size",
        "Entry",
        "Mark",
        "Liq Price",
        "Unrealized PnL",
        "Funding",
        "Leverage",
    ]
    .map(String::from)
    .to_vec();
    let rows: Vec<Vec<String>> = if view.positions.is_empty() {
        vec![vec![EMPTY.into(); headers.len()]]
    } else {
        view.positions
            .iter()
            .map(|v| {
                let p = &v.position;
                vec![
                    p.symbol.to_string(),
                    p.side.to_string(),
                    format!("{:.8}", p.size),
                    format!("{:.2}", p.entry_price),
                    price_cell(v.mark_price),
                    format!("{:.2}", v.liquidation_price),
                    or_empty(v.unrealized_pnl().map(|u| format!("{u:+.2}"))),
                    format!("{:.4}", p.unrealized_funding),
                    format!("{:.1}x", p.leverage),
                ]
            })
            .collect()
    };
    let json_positions: Vec<Value> = view
        .positions
        .iter()
        .map(|v| {
            let p = &v.position;
            json!({
                "symbol": p.symbol,
                "side": p.side.to_string(),
                "size": p.size,
                "entry_price": p.entry_price,
                // An unpriced row keeps entry figures; `unpriced_symbols` names it.
                "mark_price": v.mark_price.unwrap_or(p.entry_price),
                "liquidation_price": v.liquidation_price,
                "unrealized_pnl": v.unrealized_pnl().unwrap_or_default(),
                "unrealized_funding": p.unrealized_funding,
                "leverage": p.leverage.get(),
            })
        })
        .collect();
    CommandOutput::records(
        fp_json(with_freshness(
            json!({
                "positions": json_positions,
                "count": view.positions.len(),
            }),
            &view.freshness,
        )),
        headers,
        rows,
    )
}

pub(super) fn fills(fills: &[Fill]) -> CommandOutput {
    let headers: Vec<String> = [
        "[FP] Fill ID",
        "Order ID",
        "Symbol",
        "Side",
        "Size",
        "Price",
        "Fee",
        "Realized PnL",
        "Type",
        "Time",
    ]
    .map(String::from)
    .to_vec();
    let rows: Vec<Vec<String>> = if fills.is_empty() {
        vec![vec![EMPTY.into(); headers.len()]]
    } else {
        fills
            .iter()
            .map(|f| {
                vec![
                    f.id.to_string(),
                    f.order_id.to_string(),
                    f.symbol.to_string(),
                    f.side.to_string(),
                    format!("{:.8}", f.size),
                    format!("{:.2}", f.price),
                    format!("{:.4}", f.fee),
                    or_empty(f.realized_pnl.map(|p| format!("{p:+.2}"))),
                    f.kind.to_string(),
                    kraken_recording::format_instant(f.filled_at),
                ]
            })
            .collect()
    };
    let json_fills: Vec<Value> = fills
        .iter()
        .map(|f| {
            json!({
                "id": f.id,
                "order_id": f.order_id,
                "symbol": f.symbol,
                "side": f.side.to_string(),
                "size": f.size,
                "price": f.price,
                "fee": f.fee,
                "realized_pnl": f.realized_pnl,
                "fill_type": f.kind.to_string(),
                "client_order_id": f.client_order_id,
                "filled_at": f.filled_at,
            })
        })
        .collect();
    CommandOutput::records(
        fp_json(json!({ "fills": json_fills, "count": fills.len() })),
        headers,
        rows,
    )
}

pub(super) fn history(events: &[HistoryEvent]) -> CommandOutput {
    let headers: Vec<String> = ["[FP] ID", "Event", "Symbol", "Amount", "Details", "Time"]
        .map(String::from)
        .to_vec();
    let rows: Vec<Vec<String>> = if events.is_empty() {
        vec![vec![EMPTY.into(); headers.len()]]
    } else {
        events
            .iter()
            .map(|h| {
                vec![
                    h.id.to_string(),
                    h.kind.to_string(),
                    or_empty(h.symbol.as_ref()),
                    format!("{:+.4}", h.amount),
                    h.details.clone(),
                    kraken_recording::format_instant(h.timestamp),
                ]
            })
            .collect()
    };
    let json_history: Vec<Value> = events
        .iter()
        .map(|h| {
            json!({
                "id": h.id,
                "event_type": h.kind.to_string(),
                "symbol": h.symbol,
                "amount": h.amount,
                "details": h.details,
                "timestamp": h.timestamp,
            })
        })
        .collect();
    CommandOutput::records(
        fp_json(json!({ "history": json_history, "count": events.len() })),
        headers,
        rows,
    )
}

pub(super) fn leverage_preferences(preferences: &[(Perpetual, Leverage)]) -> CommandOutput {
    let rows: Vec<Vec<String>> = if preferences.is_empty() {
        vec![vec![EMPTY.into(), "No preferences set".into()]]
    } else {
        preferences
            .iter()
            .map(|(symbol, leverage)| vec![symbol.to_string(), format!("{leverage:.1}x")])
            .collect()
    };
    let json_preferences: serde_json::Map<String, Value> = preferences
        .iter()
        .map(|(symbol, leverage)| (symbol.to_string(), json!(leverage.get())))
        .collect();
    CommandOutput::records(
        fp_json(json!({ "leverage_preferences": json_preferences })),
        vec!["[FP] Symbol".into(), "Max Leverage".into()],
        rows,
    )
}

pub(super) fn leverage_set(symbol: &Perpetual, leverage: Leverage) -> CommandOutput {
    CommandOutput::key_value(
        vec![
            mode_row(),
            ("Action".into(), "Leverage preference set".into()),
            ("Symbol".into(), symbol.to_string()),
            ("Leverage".into(), format!("{leverage:.1}x")),
        ],
        fp_json(json!({
            "action": "leverage_set",
            "symbol": symbol,
            "leverage": leverage.get(),
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::assert_output_schema;
    use kraken_paper::futures::trade::{OrderType, TriggerSignal};
    use rust_decimal_macros::dec;

    fn stop_order() -> Order {
        let now = chrono::Utc::now();
        Order {
            id: "FP-00001".into(),
            symbol: "PF_XBTUSD".parse().unwrap(),
            side: OrderSide::Buy,
            size: dec!(0.1),
            order_type: OrderType::Stop,
            price: None,
            stop_price: Some(dec!(85000)),
            trigger_signal: Some(TriggerSignal::Mark),
            client_order_id: None,
            reduce_only: false,
            leverage: Leverage::try_from(dec!(10)).unwrap(),
            reserved_margin: dec!(850),
            trailing_stop_max_deviation: None,
            trailing_stop_deviation_unit: None,
            trailing_anchor: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn orders_and_order_status_show_a_stop_orders_stop_price_and_trigger() {
        // A stop placed without a price has only these two; both outputs left
        // them out. Ported from GitHub PR #55.
        let stop = stop_order();

        let orders = open_orders(std::slice::from_ref(&stop));
        let order = &orders.data["open_orders"][0];
        assert_output_schema("kraken_futures_paper_orders", &orders.data);
        assert_eq!(order["id"], "FP-00001");
        assert_eq!(order["order_id"], order["id"]);
        assert_eq!(order["type"], "stop");
        assert_eq!(order["order_type"], order["type"]);
        assert_eq!(order["stop_price"], json!(dec!(85000)));
        assert_eq!(order["trigger_signal"], "mark");
        assert_eq!(order["side"], "buy");
        assert_eq!(order["leverage"], json!(10), "leverage stays a number");
        assert_eq!(orders.rows[0][6], "85000.00");
        assert_eq!(orders.rows[0][7], "mark");

        let status = order_status(&stop);
        assert_output_schema("kraken_futures_paper_order_status", &status.data);
        assert_eq!(status.data["order_id"], "FP-00001");
        assert_eq!(status.data["type"], "stop");
        assert_eq!(status.data["order_type"], status.data["type"]);
        assert_eq!(status.data["stop_price"], json!(dec!(85000)));
        assert_eq!(status.data["trigger_signal"], "mark");
        assert!(
            status
                .rows
                .iter()
                .any(|r| r[0] == "Stop Price" && r[1] == "85000.00")
        );
        assert!(
            status
                .rows
                .iter()
                .any(|r| r[0] == "Trigger Signal" && r[1] == "mark")
        );
    }

    #[test]
    fn every_futures_order_type_renders_under_its_advertised_name() {
        use crate::commands::futures_paper::input::engine_order_type;
        use clap::ValueEnum as _;
        use kraken_contract::value_types::FuturesOrderType;

        for &kind in FuturesOrderType::value_variants() {
            let order = Order {
                order_type: engine_order_type(kind),
                ..stop_order()
            };
            let open = open_orders(std::slice::from_ref(&order));
            let status = order_status(&order);
            assert_output_schema("kraken_futures_paper_orders", &open.data);
            assert_output_schema("kraken_futures_paper_order_status", &status.data);
            let token = kind.to_possible_value().unwrap();
            assert_eq!(open.data["open_orders"][0]["order_type"], token.get_name());
            assert_eq!(status.data["order_type"], token.get_name());
        }
    }

    #[test]
    fn futures_paper_mutations_match_the_advertised_schemas() {
        let order = stop_order();
        assert_output_schema("kraken_futures_paper_edit_order", &amended(&order).data);
        assert_output_schema("kraken_futures_paper_cancel", &cancelled(&order).data);
        let placed = OrderPlacement {
            order_id: order.id,
            status: OrderStatus::Open,
            fills: Vec::new(),
            message: None,
        };
        for (side, tool) in [
            (OrderSide::Buy, "kraken_futures_paper_buy"),
            (OrderSide::Sell, "kraken_futures_paper_sell"),
        ] {
            assert_output_schema(tool, &placement(&order.symbol, side, &placed).data);
        }
    }

    #[test]
    fn an_unpriced_position_shows_a_dash_and_is_named() {
        use kraken_paper::futures::{
            Position,
            account::{PositionView, Positions},
            types::PositionSide,
        };
        let now = chrono::Utc::now();
        let eth: Perpetual = "PF_ETHUSD".parse().unwrap();
        let view = Positions {
            positions: vec![PositionView {
                position: Position {
                    symbol: eth.clone(),
                    side: PositionSide::Long,
                    size: dec!(1),
                    entry_price: dec!(3000),
                    leverage: Leverage::try_from(dec!(10)).unwrap(),
                    unrealized_funding: Decimal::ZERO,
                    last_funding_time: now,
                    created_at: now,
                    updated_at: now,
                },
                mark_price: None,
                liquidation_price: dec!(2760),
            }],
            freshness: Freshness {
                last_reconciled_at: None,
                unpriced_symbols: vec![eth],
            },
        };
        let out = positions(&view);
        assert_eq!(out.rows[0][4], EMPTY, "mark");
        assert_eq!(out.rows[0][6], EMPTY, "unrealized pnl");
        assert_eq!(out.data["unpriced_symbols"], json!(["PF_ETHUSD"]));
        assert_eq!(out.data["positions"][0]["mark_price"], json!(dec!(3000)));
    }

    #[test]
    fn a_batch_row_that_placed_nothing_is_not_a_success() {
        use kraken_paper::futures::trade::{BatchOrderResult, BatchOutcome};
        let out = batch(&[BatchOrderResult {
            symbol: "PF_XBTUSD".parse().unwrap(),
            outcome: BatchOutcome::Unfilled {
                order_id: "FP-00003".into(),
                status: OrderStatus::Rejected,
                message: Some("FOK: insufficient depth".into()),
            },
        }]);
        assert_output_schema("kraken_futures_paper_batch_order", &out.data);
        let row = &out.data["results"][0];
        assert_eq!(row["success"], false);
        assert_eq!(row["order_id"], "FP-00003");
        assert_eq!(row["error"], "FOK: insufficient depth");
    }

    #[test]
    fn fp_json_injects_mode() {
        assert_eq!(fp_json(json!({ "a": 1 }))["mode"], "futures_paper");
    }
}
