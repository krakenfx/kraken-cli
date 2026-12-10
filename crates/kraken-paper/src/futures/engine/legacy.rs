//! Reading an account as 0.4.x and 0.5.x saved it, so an upgrade keeps its
//! orders and positions. Both saved every number as a JSON float, sides as
//! `Long`/`Short`, and fill and history kinds as this build still spells
//! them; they differ only in order types and triggers (`TakeProfit` in 0.4.x,
//! `take-profit` in 0.5.x).

use super::{Fill, FillKind, HistoryEvent, HistoryKind, MarginAccount, Order, Position};
use crate::{
    EventId, FillId, Rate,
    futures::{
        FuturesError, Result,
        trade::{DeviationUnit, OrderType, TriggerSignal},
        types::{ClientOrderId, Leverage, OrderId, Perpetual, PositionSide},
    },
};
use chrono::{DateTime, Utc};
use kraken_core::OrderSide;
use kraken_types::futures::{DeviationError, TrailingDeviation};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::collections::BTreeMap;

/// A legacy number: a JSON float the old build wrote and read back through
/// `f64`, so it is read the same way.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(try_from = "f64")]
struct Number(Decimal);

impl TryFrom<f64> for Number {
    type Error = rust_decimal::Error;

    /// `Display` writes no exponent, so float noise past 28 places rounds.
    fn try_from(float: f64) -> std::result::Result<Self, Self::Error> {
        float.to_string().parse().map(Self)
    }
}

/// A legacy number held to the range its current type enforces, so a value
/// this build refuses fails the read naming itself and where it sits.
#[derive(Debug, Deserialize)]
#[serde(
    try_from = "Number",
    bound = "T: TryFrom<Decimal>, T::Error: std::fmt::Display"
)]
struct Checked<T>(T);

impl<T: TryFrom<Decimal>> TryFrom<Number> for Checked<T> {
    type Error = T::Error;

    fn try_from(number: Number) -> std::result::Result<Self, Self::Error> {
        T::try_from(number.0).map(Self)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
enum Side {
    Long,
    Short,
}

#[derive(Debug, Clone, Copy, Deserialize)]
enum LegacyOrderType {
    #[serde(alias = "market")]
    Market,
    #[serde(alias = "limit")]
    Limit,
    #[serde(alias = "post")]
    Post,
    #[serde(alias = "stop")]
    Stop,
    #[serde(alias = "take-profit")]
    TakeProfit,
    #[serde(alias = "ioc")]
    Ioc,
    #[serde(alias = "trailing-stop")]
    TrailingStop,
    #[serde(alias = "fok")]
    Fok,
}

#[derive(Debug, Clone, Copy, Deserialize)]
enum LegacyTrigger {
    #[serde(alias = "mark")]
    Mark,
    #[serde(alias = "index")]
    Index,
    #[serde(alias = "last")]
    Last,
}

#[derive(Debug, Deserialize)]
struct LegacyAccount {
    collateral: Number,
    currency: String,
    fee_rate: Checked<Rate>,
    starting_collateral: Number,
    #[serde(default)]
    open_orders: Vec<LegacyOrder>,
    #[serde(default)]
    positions: Vec<LegacyPosition>,
    #[serde(default)]
    fills: Vec<LegacyFill>,
    #[serde(default)]
    history: Vec<LegacyHistoryEvent>,
    #[serde(default)]
    leverage_preferences: BTreeMap<String, Checked<Leverage>>,
    /// Missing in files older than the counter; 1 is what those builds used.
    #[serde(default = "first_id")]
    next_id: u64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    #[serde(default)]
    last_reconciled_at: Option<DateTime<Utc>>,
}

fn first_id() -> u64 {
    1
}

#[derive(Debug, Deserialize)]
struct LegacyOrder {
    id: OrderId,
    symbol: Perpetual,
    side: Side,
    size: Number,
    order_type: LegacyOrderType,
    price: Option<Number>,
    stop_price: Option<Number>,
    trigger_signal: Option<LegacyTrigger>,
    client_order_id: Option<ClientOrderId>,
    reduce_only: bool,
    leverage: Checked<Leverage>,
    reserved_margin: Number,
    trailing_stop_max_deviation: Option<Number>,
    trailing_stop_deviation_unit: Option<String>,
    trailing_anchor: Option<Number>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct LegacyPosition {
    symbol: Perpetual,
    side: Side,
    size: Number,
    entry_price: Number,
    leverage: Checked<Leverage>,
    unrealized_funding: Number,
    last_funding_time: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct LegacyFill {
    id: FillId,
    order_id: OrderId,
    symbol: Perpetual,
    side: Side,
    size: Number,
    price: Number,
    fee: Number,
    realized_pnl: Option<Number>,
    fill_type: FillKind,
    client_order_id: Option<ClientOrderId>,
    filled_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct LegacyHistoryEvent {
    id: EventId,
    event_type: HistoryKind,
    symbol: Option<Perpetual>,
    amount: Number,
    details: String,
    timestamp: DateTime<Utc>,
}

impl MarginAccount {
    /// An account from a 0.4.x or 0.5.x state file; refused as `Unreadable`,
    /// naming the value this build cannot represent.
    pub(crate) fn from_legacy(json: &str) -> Result<Self> {
        serde_json::from_str(json)
            .map(account)
            .map_err(FuturesError::Unreadable)
    }
}

fn account(legacy: LegacyAccount) -> MarginAccount {
    let mut account = MarginAccount {
        collateral: legacy.collateral.0,
        currency: legacy.currency,
        fee_rate: legacy.fee_rate.0,
        starting_collateral: legacy.starting_collateral.0,
        open_orders: legacy.open_orders.into_iter().map(order).collect(),
        positions: legacy.positions.into_iter().map(position).collect(),
        fills: legacy.fills.into_iter().map(fill).collect(),
        history: legacy.history.into_iter().map(history_event).collect(),
        leverage_preferences: usable_preferences(legacy.leverage_preferences),
        next_id: legacy.next_id,
        created_at: legacy.created_at,
        updated_at: legacy.updated_at,
        last_reconciled_at: legacy.last_reconciled_at,
    };
    account.cancel_trailing_stops_live_refuses();
    account
}

/// Why live Kraken refuses a trailing stop the old engine took.
#[derive(Debug, thiserror::Error)]
enum LiveRefusal {
    #[error(transparent)]
    Deviation(#[from] DeviationError),
    /// A sell deviation past the anchor: no positive price to fire at or
    /// reserve against.
    #[error("its trailing stop has no positive stop price")]
    PastZero,
}

impl LiveRefusal {
    fn of(order: &Order) -> Option<Self> {
        order.trailing_anchor?;
        let unit = order.trailing_stop_deviation_unit.unwrap_or_default();
        if let Some(Err(error)) = order
            .trailing_stop_max_deviation
            .map(|amount| TrailingDeviation::new(amount, unit))
        {
            return Some(error.into());
        }
        order
            .stop_price
            .is_some_and(|stop| stop <= Decimal::ZERO)
            .then_some(Self::PastZero)
    }
}

impl MarginAccount {
    fn cancel_trailing_stops_live_refuses(&mut self) {
        let saved = std::mem::take(&mut self.open_orders);
        for order in saved {
            match LiveRefusal::of(&order) {
                None => self.open_orders.push(order),
                Some(refusal) => self.cancel_on_load(order, &refusal),
            }
        }
    }

    fn cancel_on_load(&mut self, order: Order, refusal: &LiveRefusal) {
        tracing::warn!(order_id = %order.id, %refusal, "cancelled a saved trailing stop live Kraken refuses");
        let id = self.mint::<EventId>();
        self.history.push(HistoryEvent {
            id,
            kind: HistoryKind::OrderCancelled,
            symbol: Some(order.symbol),
            amount: Decimal::ZERO,
            details: format!("Cancelled order {} on load: {refusal}", order.id),
            // Load never saves, so each read of the unsaved file must
            // produce this same event: stamp it with the file's last write.
            timestamp: self.updated_at,
        });
    }
}

/// 0.5 stored any `PF_`/`PI_` key `set-leverage` was given. One that is not
/// a perpetual never applies to an order, so it is dropped, not fatal.
fn usable_preferences(
    stored: BTreeMap<String, Checked<Leverage>>,
) -> BTreeMap<Perpetual, Leverage> {
    stored
        .into_iter()
        .filter_map(|(key, leverage)| match key.parse::<Perpetual>() {
            Ok(symbol) => Some((symbol, leverage.0)),
            Err(error) => {
                tracing::warn!(key, %error, "dropped a leverage preference no order can use");
                None
            }
        })
        .collect()
}

/// Orders and fills now carry the order's side; positions keep long/short.
fn order_side(side: Side) -> OrderSide {
    match side {
        Side::Long => OrderSide::Buy,
        Side::Short => OrderSide::Sell,
    }
}

fn position_side(side: Side) -> PositionSide {
    match side {
        Side::Long => PositionSide::Long,
        Side::Short => PositionSide::Short,
    }
}

fn order(o: LegacyOrder) -> Order {
    let mut order = Order {
        id: o.id,
        symbol: o.symbol,
        side: order_side(o.side),
        size: o.size.0,
        order_type: match o.order_type {
            LegacyOrderType::Market => OrderType::Market,
            LegacyOrderType::Limit => OrderType::Limit,
            LegacyOrderType::Post => OrderType::Post,
            LegacyOrderType::Stop => OrderType::Stop,
            LegacyOrderType::TakeProfit => OrderType::TakeProfit,
            LegacyOrderType::Ioc => OrderType::Ioc,
            LegacyOrderType::TrailingStop => OrderType::TrailingStop,
            LegacyOrderType::Fok => OrderType::Fok,
        },
        price: o.price.map(|n| n.0),
        stop_price: o.stop_price.map(|n| n.0),
        trigger_signal: o.trigger_signal.map(|t| match t {
            LegacyTrigger::Mark => TriggerSignal::Mark,
            LegacyTrigger::Index => TriggerSignal::Index,
            LegacyTrigger::Last => TriggerSignal::Last,
        }),
        client_order_id: o.client_order_id,
        reduce_only: o.reduce_only,
        leverage: o.leverage.0,
        reserved_margin: o.reserved_margin.0,
        trailing_stop_max_deviation: o.trailing_stop_max_deviation.map(|n| n.0),
        // The old engine measured any unit but `quote_currency` in percent.
        trailing_stop_deviation_unit: o.trailing_stop_deviation_unit.map(|unit| {
            if unit == "quote_currency" {
                DeviationUnit::QuoteCurrency
            } else {
                DeviationUnit::Percent
            }
        }),
        trailing_anchor: o.trailing_anchor.map(|n| n.0),
        created_at: o.created_at,
        updated_at: o.updated_at,
    };
    // The old engine saved a different `stop_price` and reserve for a trailing
    // stop; re-derive both from its anchor so reads agree before a reconcile.
    if let Some(anchor) = order.trailing_anchor {
        order.trail(anchor);
    }
    order
}

fn position(p: LegacyPosition) -> Position {
    Position {
        symbol: p.symbol,
        side: position_side(p.side),
        size: p.size.0,
        entry_price: p.entry_price.0,
        leverage: p.leverage.0,
        unrealized_funding: p.unrealized_funding.0,
        // Every build stamped this at open; a gap restarts funding at open.
        last_funding_time: p.last_funding_time.unwrap_or(p.created_at),
        created_at: p.created_at,
        updated_at: p.updated_at,
    }
}

fn fill(f: LegacyFill) -> Fill {
    Fill {
        id: f.id,
        order_id: f.order_id,
        symbol: f.symbol,
        side: order_side(f.side),
        size: f.size.0,
        price: f.price.0,
        fee: f.fee.0,
        realized_pnl: f.realized_pnl.map(|n| n.0),
        kind: f.fill_type,
        client_order_id: f.client_order_id,
        filled_at: f.filled_at,
    }
}

fn history_event(h: LegacyHistoryEvent) -> HistoryEvent {
    HistoryEvent {
        id: h.id,
        kind: h.event_type,
        symbol: h.symbol,
        amount: h.amount.0,
        details: h.details,
        timestamp: h.timestamp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    // Written by the 0.4.1 and 0.5.1 release binaries against live prices;
    // 0.5 could not read the 0.4 file.
    const V0_4_1: &str = include_str!("fixtures/state-v0.4.1.json");
    const V0_5_1: &str = include_str!("fixtures/state-v0.5.1.json");

    #[test]
    fn a_legacy_float_past_28_places_reads_as_zero() {
        let Number(noise) = serde_json::from_str("1e-30").unwrap();
        assert_eq!(noise, Decimal::ZERO);
    }

    #[test]
    fn a_0_5_state_file_keeps_its_orders_positions_fills_and_history() {
        let account = MarginAccount::from_legacy(V0_5_1).unwrap();
        assert_eq!(account.open_orders.len(), 4);
        assert_eq!(account.positions.len(), 2);
        assert_eq!(account.fills.len(), 6);
        assert_eq!(account.history.len(), 2);
        assert_eq!(account.next_id, 20, "new ids follow on, never collide");
        assert_eq!(
            account.collateral,
            dec!(9999.319438),
            "every digit the file holds"
        );

        let kinds: Vec<_> = account.open_orders.iter().map(|o| o.order_type).collect();
        assert_eq!(
            kinds,
            [
                OrderType::Limit,
                OrderType::Stop,
                OrderType::TakeProfit,
                OrderType::TrailingStop
            ]
        );
        let stop = &account.open_orders[1];
        assert_eq!(
            (stop.side, stop.trigger_signal),
            (OrderSide::Sell, Some(TriggerSignal::Mark)),
            "a saved Short order is a sell"
        );
        assert_eq!(
            account.open_orders[3].trailing_stop_deviation_unit,
            Some(DeviationUnit::QuoteCurrency)
        );
        assert_eq!(
            account.open_orders[0]
                .client_order_id
                .as_ref()
                .map(ClientOrderId::as_str),
            Some("fixture-limit")
        );
        let sides: Vec<_> = account.positions.iter().map(|p| p.side).collect();
        assert_eq!(sides, [PositionSide::Long, PositionSide::Short]);
        let fills: Vec<_> = account.fills.iter().map(|f| f.kind).collect();
        assert!(fills.contains(&FillKind::LimitFill) && fills.contains(&FillKind::Triggered));
        assert_eq!(
            account
                .leverage_preferences
                .get(&"PF_XBTUSD".parse().unwrap()),
            Some(&Leverage::try_from(dec!(10)).unwrap())
        );
    }

    #[test]
    fn a_saved_trailing_stop_reads_the_stop_and_reserve_its_anchor_implies() {
        let account = MarginAccount::from_legacy(V0_5_1).unwrap();
        let trailing = &account.open_orders[3];
        assert_eq!(trailing.stop_price, Some(dec!(74316)));
        assert_eq!(trailing.reserved_margin, dec!(7.4316));
    }

    /// The 0.5.1 file with FP-00010 turned into a sell whose 80000 deviation
    /// passes its 73816 anchor, which the old engine accepted.
    fn v0_5_1_with_a_sell_trailing_stop_past_zero() -> String {
        let mut stored: serde_json::Value = serde_json::from_str(V0_5_1).unwrap();
        let trailing = &mut stored["open_orders"][3];
        assert_eq!(trailing["id"], "FP-00010");
        trailing["side"] = "Short".into();
        trailing["trailing_stop_max_deviation"] = serde_json::json!(80000);
        stored.to_string()
    }

    #[test]
    fn a_saved_sell_trailing_stop_past_its_anchor_is_cancelled_on_load() {
        let stored = v0_5_1_with_a_sell_trailing_stop_past_zero();
        let account = MarginAccount::from_legacy(&stored).unwrap();
        assert!(
            account
                .open_orders
                .iter()
                .all(|o| o.id.as_str() != "FP-00010")
        );
        let cancelled = account.history.last().unwrap();
        assert_eq!(cancelled.kind, HistoryKind::OrderCancelled);
        assert!(cancelled.details.contains("FP-00010"));
    }

    /// The 0.5.1 file with FP-00010 trailing by `deviation` percent.
    fn v0_5_1_with_a_percent_trailing_stop(deviation: Decimal) -> MarginAccount {
        let mut stored: serde_json::Value = serde_json::from_str(V0_5_1).unwrap();
        let trailing = &mut stored["open_orders"][3];
        assert_eq!(trailing["id"], "FP-00010");
        trailing["trailing_stop_deviation_unit"] = "percent".into();
        trailing["trailing_stop_max_deviation"] = serde_json::to_value(deviation).unwrap();
        MarginAccount::from_legacy(&stored.to_string()).unwrap()
    }

    fn is_open(account: &MarginAccount, id: &str) -> bool {
        account.open_orders.iter().any(|o| o.id.as_str() == id)
    }

    #[test]
    fn a_saved_percent_trailing_stop_live_kraken_refuses_is_cancelled_on_load() {
        for refused in [dec!(0.09), dec!(60)] {
            let account = v0_5_1_with_a_percent_trailing_stop(refused);
            assert!(!is_open(&account, "FP-00010"), "{refused}");
            let cancelled = account.history.last().unwrap();
            assert_eq!(cancelled.kind, HistoryKind::OrderCancelled);
            assert!(
                cancelled.details.contains("from 0.1 to 50"),
                "{cancelled:?}"
            );
        }
    }

    #[test]
    fn a_saved_percent_trailing_stop_at_either_boundary_stays_open() {
        for accepted in [dec!(0.1), dec!(50)] {
            let account = v0_5_1_with_a_percent_trailing_stop(accepted);
            assert!(is_open(&account, "FP-00010"), "{accepted}");
        }
    }

    #[test]
    fn every_read_of_an_unsaved_legacy_file_records_the_same_cancel() {
        let stored = v0_5_1_with_a_sell_trailing_stop_past_zero();
        let first = MarginAccount::from_legacy(&stored).unwrap();
        let second = MarginAccount::from_legacy(&stored).unwrap();
        assert_eq!(first, second);
        let cancels = first
            .history
            .iter()
            .filter(|event| event.kind == HistoryKind::OrderCancelled)
            .filter(|event| event.details.contains("FP-00010"))
            .count();
        assert_eq!(cancels, 1);
    }

    #[test]
    fn a_0_4_file_reads_its_order_types_and_triggers_by_variant_name() {
        let account = MarginAccount::from_legacy(V0_4_1).unwrap();
        assert_eq!(account.open_orders.len(), 4);
        assert_eq!(account.open_orders[2].order_type, OrderType::TakeProfit);
        assert_eq!(
            account.open_orders[2].trigger_signal,
            Some(TriggerSignal::Index)
        );
        assert_eq!(account.fills.len(), 6);
    }

    #[test]
    fn an_unknown_fill_type_is_unreadable_not_guessed() {
        let damaged = V0_5_1.replacen("\"limit_fill\"", "\"maker\"", 1);
        assert!(matches!(
            MarginAccount::from_legacy(&damaged),
            Err(FuturesError::Unreadable(_))
        ));
    }

    #[test]
    fn a_leverage_key_no_order_can_use_is_dropped_not_fatal() {
        let stored = V0_5_1.replacen(
            r#""PF_XBTUSD": 10.0"#,
            r#""PF_XBTUSD": 10.0, "PF_XBT-USD": 5.0"#,
            1,
        );
        let account = MarginAccount::from_legacy(&stored).unwrap();
        assert_eq!(account.open_orders.len(), 4);
        assert_eq!(account.positions.len(), 2);
        assert_eq!(
            account.leverage_preferences.keys().collect::<Vec<_>>(),
            [&"PF_XBTUSD".parse::<Perpetual>().unwrap()]
        );
    }

    #[test]
    fn a_stored_leverage_out_of_range_is_named_in_the_refusal() {
        let stored = V0_5_1.replacen(r#""PF_XBTUSD": 10.0"#, r#""PF_XBTUSD": 500.0"#, 1);
        let err = MarginAccount::from_legacy(&stored).unwrap_err();
        assert!(
            err.to_string()
                .contains("leverage must be between 1 and 200, got 500"),
            "{err}"
        );
    }

    #[test]
    fn a_migrated_account_saves_in_the_current_format_and_reads_back() {
        let account = MarginAccount::from_legacy(V0_5_1).unwrap();
        let saved = serde_json::to_string(&account).unwrap();
        assert_eq!(
            serde_json::from_str::<MarginAccount>(&saved).unwrap(),
            account
        );
    }
}
