//! The tables of the trading receipts [`kraken_workspace::receipt`] defines:
//! one renderer per action, whichever ledger produced the receipt, so a verb
//! reads the same before and after promotion.

use crate::output::{OwnTable, Table, cost_rows, fixed, mode_label};
use kraken_core::OrderType;
use kraken_types::TxId;
use kraken_workspace::receipt::{
    AllOrdersCancelled, CostOutcome, OrderCancelled, OrderReceipt, PaperPlacement, ReceiptCore,
    ReceiptStatus, TradeMode, VenueCancel,
};

/// `order buy` is the verb that survives promotion unchanged, so its receipt
/// is where a user finds out which kind of money moved: the mode leads it in
/// both modes, never a lowercase word further down.
impl OwnTable for OrderReceipt {
    fn table(&self) -> Table {
        let core = &self.core;
        let mut rows = vec![mode_row(core.mode), ("Action", action(core))];
        if let Some(order_id) = &core.order_id {
            rows.push(("Order ID", order_id.clone()));
        }
        rows.extend([
            ("Pair", core.pair.clone()),
            ("OrderSide", core.side.to_string()),
            ("Type", core.order_type.to_string()),
            ("Volume", fixed(core.volume, 8)),
        ]);
        if let Some(price) = core.price {
            rows.push(("Price", fixed(price, 2)));
        }
        if let Some(fill) = &self.paper {
            rows.extend([
                ("Trade ID", fill.trade_id.clone()),
                ("Fee", fixed(fill.fee, 4)),
                ("Cost", fixed(fill.cost, 2)),
            ]);
        }
        match &self.cost {
            Some(CostOutcome::Estimated(cost)) => rows.extend(cost_rows(cost)),
            Some(CostOutcome::Unavailable(category)) => {
                rows.push(("Cost", format!("not read ({category})")));
            }
            None => {}
        }
        if core.status == ReceiptStatus::Validated {
            rows.push(("Placed", "no — --validate only checked the order".into()));
        }
        Table::key_value(rows)
    }
}

/// The simulator verbs keep their own JSON but print the order receipt, so
/// `paper buy` and `order buy` read alike.
impl OwnTable for PaperPlacement {
    fn table(&self) -> Table {
        OrderReceipt::from(&self.0).table()
    }
}

impl OwnTable for OrderCancelled {
    fn table(&self) -> Table {
        match self {
            Self::Simulated(order) => Table::key_value([
                mode_row(TradeMode::Paper),
                ("Action", "Order cancelled".into()),
                ("Order ID", order.id.to_string()),
                ("Pair", order.pair.clone()),
                ("OrderSide", order.side.to_string()),
                (
                    "Released",
                    format!(
                        "{} {}",
                        fixed(order.reserved_amount, 8),
                        order.reserved_asset
                    ),
                ),
            ]),
            Self::Venue(venue) => {
                let one = match venue {
                    VenueCancel::Txids { totals, .. } => totals.count == 1,
                    VenueCancel::Counted(totals) => totals.count == 1,
                };
                venue_table(
                    venue,
                    if one {
                        "Order cancelled"
                    } else {
                        "Orders cancelled"
                    },
                )
            }
        }
    }
}

impl OwnTable for AllOrdersCancelled {
    fn table(&self) -> Table {
        const ACTION: &str = "All orders cancelled";
        match self {
            Self::Simulated(count) => Table::key_value([
                mode_row(TradeMode::Paper),
                ("Action", ACTION.into()),
                ("Cancelled", count.to_string()),
            ]),
            Self::Venue(venue) => venue_table(venue, ACTION),
        }
    }
}

/// A cancel at the real account's venue, worded as `action`.
fn venue_table(venue: &VenueCancel, action: &str) -> Table {
    let mut rows = vec![mode_row(TradeMode::Live)];
    let mut footer = Vec::new();
    match venue {
        VenueCancel::Txids {
            totals,
            cancelled,
            already_gone,
            ..
        } => {
            if !already_gone.is_empty() {
                // A fact about the whole cancel, so it leads with the context rows.
                rows.push(("Already gone at the venue", already_gone.len().to_string()));
                footer.push(format!(
                    "The venue holds no order with {}: nothing left to cancel there. Still \
                     recorded here until it answers for {} — see `open-orders`.",
                    listed(already_gone),
                    if already_gone.len() == 1 {
                        "it"
                    } else {
                        "them"
                    },
                ));
            }
            append_cancel_totals(&mut rows, action, totals.count, totals.pending);
            rows.push(("Order IDs", listed(cancelled)));
        }
        VenueCancel::Counted(totals) => {
            append_cancel_totals(&mut rows, action, totals.count, totals.pending);
        }
    }
    let mut table = Table::key_value(rows);
    table.footer = footer;
    table
}

fn append_cancel_totals(
    rows: &mut Vec<(&'static str, String)>,
    action: &str,
    count: u64,
    pending: Option<bool>,
) {
    let (action, label) = match pending {
        Some(true) => ("Cancellation pending", "Venue count"),
        _ if count == 0 => ("No orders cancelled", "Cancelled"),
        _ => (action, "Cancelled"),
    };
    rows.extend([("Action", action.to_owned()), (label, count.to_string())]);
    if let Some(pending) = pending {
        rows.push(("Pending", pending.to_string()));
    }
}

/// The one-line "what just happened", the same sentence for either ledger.
fn action(core: &ReceiptCore) -> String {
    let side = core.side;
    let kind = match core.order_type {
        OrderType::Market => "Market",
        OrderType::Limit => "Limit",
        other @ (OrderType::Iceberg
        | OrderType::StopLoss
        | OrderType::StopLossLimit
        | OrderType::TakeProfit
        | OrderType::TakeProfitLimit
        | OrderType::TrailingStop
        | OrderType::TrailingStopLimit
        | OrderType::SettlePosition) => return format!("{other} {side}: {:?}", core.status),
    };
    match core.status {
        ReceiptStatus::Validated => format!("{kind} {side} validated, NOT placed"),
        // A simulated market order comes back `Filled`, so this is the venue's:
        // accepted, its fill not yet reported. "placed" next to paper's
        // "executed" would read as a market order that failed to fill.
        ReceiptStatus::Submitted if core.order_type == OrderType::Market => {
            format!("Market {side} placed at the venue; the fill lands on the next read")
        }
        ReceiptStatus::Submitted => format!("{kind} {side} order placed"),
        ReceiptStatus::Filled => format!("{kind} {side} executed"),
    }
}

fn mode_row(mode: TradeMode) -> (&'static str, String) {
    ("Mode", mode_label(mode).to_owned())
}

fn listed(txids: &[TxId]) -> String {
    txids
        .iter()
        .map(TxId::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::test_support::{assert_output_schema, resting_spot_order as resting},
        output::CommandOutput,
    };
    use kraken_core::OrderSide;
    use kraken_paper::spot::{PaperOrderType, PaperTrade, Placement};
    use kraken_workspace::receipt::CancelCount;
    use rust_decimal_macros::dec;

    fn rows(table: &Table) -> Vec<(&str, &str)> {
        table
            .rows
            .iter()
            .map(|row| (row[0].as_str(), row[1].as_str()))
            .collect()
    }

    fn filled() -> PaperTrade {
        PaperTrade {
            id: "PAPER-00002".into(),
            order_id: "PAPER-00001".into(),
            pair: "BTCUSD".into(),
            base: "BTC".into(),
            quote: "USD".into(),
            side: OrderSide::Buy,
            volume: dec!(0.01),
            price: dec!(70010),
            fee: dec!(1.82026),
            cost: dec!(700.1),
            filled_at: "2026-01-01T00:00:00Z".parse().unwrap(),
            reference_quote: None,
            order_type: None,
        }
    }

    fn fill(order_type: PaperOrderType) -> Placement {
        Placement::Filled {
            trade: PaperTrade {
                order_type: Some(order_type),
                ..filled()
            },
        }
    }

    fn venue_limit(status: ReceiptStatus) -> OrderReceipt {
        OrderReceipt {
            core: ReceiptCore {
                mode: TradeMode::Live,
                status,
                order_id: Some("OTX-1".into()),
                pair: "BTCUSD".into(),
                side: OrderSide::Buy,
                order_type: OrderType::Limit,
                volume: dec!(0.01),
                price: Some(dec!(60000)),
            },
            venue: None,
            paper: None,
            cost: None,
        }
    }

    #[test]
    fn spot_placement_and_cancel_modes_match_the_advertised_schemas() {
        for (side, order_tool, paper_tool) in [
            (OrderSide::Buy, "kraken_order_buy", "kraken_paper_buy"),
            (OrderSide::Sell, "kraken_order_sell", "kraken_paper_sell"),
        ] {
            let mut live = venue_limit(ReceiptStatus::Submitted);
            live.core.side = side;
            assert_output_schema(order_tool, &CommandOutput::own_table(&live).unwrap().data);
            for placement in [
                Placement::Limit {
                    order: kraken_paper::spot::PaperOrder { side, ..resting() },
                },
                Placement::Filled {
                    trade: PaperTrade { side, ..filled() },
                },
            ] {
                let routed = OrderReceipt::from(&placement);
                assert_output_schema(order_tool, &CommandOutput::own_table(&routed).unwrap().data);
                let paper = PaperPlacement(placement);
                assert_output_schema(paper_tool, &CommandOutput::own_table(&paper).unwrap().data);
            }
        }
        let paper = CommandOutput::own_table(&OrderCancelled::Simulated(resting())).unwrap();
        assert_output_schema("kraken_order_cancel", &paper.data);
        assert_output_schema("kraken_paper_cancel", &paper.data);
        for venue in [
            VenueCancel::Counted(CancelCount {
                count: 1,
                pending: None,
            }),
            VenueCancel::Txids {
                totals: CancelCount {
                    count: 1,
                    pending: None,
                },
                has_count_only: false,
                cancelled: vec![TxId::new("OTX-1")],
                already_gone: vec![],
            },
            VenueCancel::Txids {
                totals: CancelCount {
                    count: 0,
                    pending: None,
                },
                has_count_only: false,
                cancelled: vec![],
                already_gone: vec![TxId::new("OTX-1")],
            },
        ] {
            let live = CommandOutput::own_table(&OrderCancelled::Venue(venue)).unwrap();
            assert_output_schema("kraken_order_cancel", &live.data);
        }
    }

    /// A limit order reads the same at the simulator and at the venue; only the
    /// mode and the minted id differ.
    #[test]
    fn a_placed_limit_order_reads_alike_on_paper_and_live() {
        let paper = PaperPlacement(Placement::Limit { order: resting() }).table();
        let live = venue_limit(ReceiptStatus::Submitted).table();
        assert_eq!(
            rows(&paper),
            [
                ("Mode", "[PAPER] Simulated Trading"),
                ("Action", "Limit buy order placed"),
                ("Order ID", "PAPER-00001"),
                ("Pair", "BTCUSD"),
                ("OrderSide", "buy"),
                ("Type", "limit"),
                ("Volume", "0.01000000"),
                ("Price", "60000.00"),
            ]
        );
        assert_eq!(
            rows(&live),
            [
                ("Mode", "[LIVE] Real Money"),
                ("Action", "Limit buy order placed"),
                ("Order ID", "OTX-1"),
                ("Pair", "BTCUSD"),
                ("OrderSide", "buy"),
                ("Type", "limit"),
                ("Volume", "0.01000000"),
                ("Price", "60000.00"),
            ]
        );
    }

    /// The simulator fills a market order at once; the venue only accepts it,
    /// and the receipt must not read as a fill that failed.
    #[test]
    fn a_market_order_reads_as_filled_on_paper_and_accepted_live() {
        let paper = PaperPlacement(fill(PaperOrderType::Market)).table();
        assert_eq!(
            rows(&paper),
            [
                ("Mode", "[PAPER] Simulated Trading"),
                ("Action", "Market buy executed"),
                ("Order ID", "PAPER-00001"),
                ("Pair", "BTCUSD"),
                ("OrderSide", "buy"),
                ("Type", "market"),
                ("Volume", "0.01000000"),
                ("Price", "70010.00"),
                ("Trade ID", "PAPER-00002"),
                ("Fee", "1.8203"),
                ("Cost", "700.10"),
            ]
        );
        let mut live = venue_limit(ReceiptStatus::Submitted);
        live.core.order_type = OrderType::Market;
        live.core.price = None;
        assert_eq!(
            rows(&live.table())[1],
            (
                "Action",
                "Market buy placed at the venue; the fill lands on the next read"
            )
        );
    }

    /// A limit the book already crossed fills at once; the venue prints it as
    /// a limit, so the simulator must too.
    #[test]
    fn a_crossing_paper_limit_reads_as_an_executed_limit_order() {
        let paper = PaperPlacement(fill(PaperOrderType::Limit)).table();
        let rows = rows(&paper);
        assert_eq!(rows[1], ("Action", "Limit buy executed"));
        assert_eq!(rows[5], ("Type", "limit"));
    }

    /// The `order buy` route to the simulator prints the same receipt as
    /// `paper buy`.
    #[test]
    fn an_order_verb_fill_prints_the_paper_verb_receipt() {
        let placement = fill(PaperOrderType::Market);
        let order_verb = OrderReceipt::from(&placement).table();
        let paper_verb = PaperPlacement(placement).table();
        assert_eq!(rows(&order_verb), rows(&paper_verb));
    }

    /// `--validate` places nothing; the table says so rather than leave the
    /// reader to infer it from an absent order id.
    #[test]
    fn a_validated_receipt_says_nothing_was_placed() {
        let mut receipt = venue_limit(ReceiptStatus::Validated);
        receipt.core.order_id = None;
        let table = receipt.table();
        let rows = rows(&table);
        assert_eq!(rows[1], ("Action", "Limit buy validated, NOT placed"));
        assert_eq!(
            rows.last(),
            Some(&("Placed", "no — --validate only checked the order"))
        );
    }

    /// An order type outside the paper vocabulary still names itself.
    #[test]
    fn a_venue_only_order_type_names_itself_and_its_status() {
        let mut receipt = venue_limit(ReceiptStatus::Submitted);
        receipt.core.order_type = OrderType::StopLoss;
        assert_eq!(
            rows(&receipt.table())[1],
            ("Action", "stop-loss buy: Submitted")
        );
    }

    /// One order cancelled reads "Order cancelled" in both modes; the venue
    /// knows only its txid, the simulator what it released.
    #[test]
    fn one_cancelled_order_reads_alike_on_paper_and_live() {
        let paper = OrderCancelled::Simulated(resting()).table();
        assert_eq!(
            rows(&paper),
            [
                ("Mode", "[PAPER] Simulated Trading"),
                ("Action", "Order cancelled"),
                ("Order ID", "PAPER-00001"),
                ("Pair", "BTCUSD"),
                ("OrderSide", "buy"),
                ("Released", "601.56000000 USD"),
            ]
        );
        let live = OrderCancelled::Venue(VenueCancel::Txids {
            totals: CancelCount {
                count: 1,
                pending: None,
            },
            has_count_only: false,
            cancelled: vec![TxId::new("OTX-1")],
            already_gone: Vec::new(),
        })
        .table();
        assert_eq!(
            rows(&live),
            [
                ("Mode", "[LIVE] Real Money"),
                ("Action", "Order cancelled"),
                ("Cancelled", "1"),
                ("Order IDs", "OTX-1"),
            ]
        );
        assert!(live.footer.is_empty());
    }

    /// A txid the venue no longer holds is a whole-cancel fact: it leads with
    /// the context rows and the footer says it stays recorded.
    #[test]
    fn a_cancel_the_venue_partly_could_not_act_on_names_what_is_gone() {
        let table = OrderCancelled::Venue(VenueCancel::Txids {
            totals: CancelCount {
                count: 2,
                pending: None,
            },
            has_count_only: false,
            cancelled: vec![TxId::new("OA"), TxId::new("OB")],
            already_gone: vec![TxId::new("OGONE")],
        })
        .table();
        assert_eq!(
            rows(&table),
            [
                ("Mode", "[LIVE] Real Money"),
                ("Already gone at the venue", "1"),
                ("Action", "Orders cancelled"),
                ("Cancelled", "2"),
                ("Order IDs", "OA, OB"),
            ]
        );
        assert_eq!(
            table.footer,
            [
                "The venue holds no order with OGONE: nothing left to cancel there. Still \
                 recorded here until it answers for it — see `open-orders`."
            ]
        );
    }

    /// A client-order-id cancel gets only a count back, and still leads with
    /// the mode like every other cancel.
    #[test]
    fn a_counted_cancel_leads_with_the_mode() {
        let table = OrderCancelled::Venue(VenueCancel::Counted(
            kraken_workspace::receipt::CancelCount {
                count: 1,
                pending: Some(true),
            },
        ))
        .table();
        assert_eq!(
            rows(&table),
            [
                ("Mode", "[LIVE] Real Money"),
                ("Action", "Cancellation pending"),
                ("Venue count", "1"),
                ("Pending", "true"),
            ]
        );
    }

    /// A sweep reads "All orders cancelled" in both modes, whether the venue
    /// answered per txid or with a bare count.
    #[test]
    fn a_sweep_reads_alike_on_paper_and_live() {
        let paper = AllOrdersCancelled::Simulated(2).table();
        assert_eq!(
            rows(&paper),
            [
                ("Mode", "[PAPER] Simulated Trading"),
                ("Action", "All orders cancelled"),
                ("Cancelled", "2"),
            ]
        );
        let workspace = AllOrdersCancelled::Venue(VenueCancel::Txids {
            totals: CancelCount {
                count: 2,
                pending: None,
            },
            has_count_only: false,
            cancelled: vec![TxId::new("OA"), TxId::new("OB")],
            already_gone: Vec::new(),
        })
        .table();
        assert_eq!(
            rows(&workspace),
            [
                ("Mode", "[LIVE] Real Money"),
                ("Action", "All orders cancelled"),
                ("Cancelled", "2"),
                ("Order IDs", "OA, OB"),
            ]
        );
        let account = AllOrdersCancelled::Venue(VenueCancel::Counted(
            kraken_workspace::receipt::CancelCount {
                count: 0,
                pending: None,
            },
        ))
        .table();
        assert_eq!(
            rows(&account),
            [
                ("Mode", "[LIVE] Real Money"),
                ("Action", "No orders cancelled"),
                ("Cancelled", "0"),
            ]
        );
    }
}
