//! The receipts the spot order verbs publish, one type per action across paper
//! and live. Backend data sits in the optional `venue` and `paper` blocks;
//! where the two published different JSON for one action, both shapes stay.

use kraken_core::{OrderSide, OrderType};
use kraken_paper::{
    FillId, OrderId,
    spot::{PaperOrder, PaperOrderType, Placement},
};
use kraken_types::{
    TxId, VenuePair,
    trade::{OrderRequest, Price},
};
use rust_decimal::Decimal;
use serde::{Serialize, Serializer};
use serde_with::skip_serializing_none;

/// Which backend executed the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeMode {
    Paper,
    Live,
}

/// The journal records where fills come from; a receipt reports which backend
/// produced them. Same distinction, two vocabularies — bridged here so the
/// renderers derive one mode label from either.
impl From<kraken_paper::spot::FillSource> for TradeMode {
    fn from(source: kraken_paper::spot::FillSource) -> Self {
        match source {
            kraken_paper::spot::FillSource::Simulated => Self::Paper,
            kraken_paper::spot::FillSource::Venue => Self::Live,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    /// Resting on the book (or accepted by the venue without a fill yet).
    Submitted,
    Filled,
    /// `--validate`: checked, never executed.
    Validated,
}

/// The substitutable identity every trading response carries, mode-agnostic.
#[skip_serializing_none]
#[derive(Debug, Clone, Serialize)]
pub struct ReceiptCore {
    pub mode: TradeMode,
    pub status: ReceiptStatus,
    pub order_id: Option<String>,
    pub pair: String,
    pub side: OrderSide,
    #[serde(rename = "type")]
    pub order_type: OrderType,
    #[serde(with = "rust_decimal::serde::str")]
    pub volume: Decimal,
    #[serde(with = "rust_decimal::serde::str_option")]
    pub price: Option<Decimal>,
}

impl ReceiptCore {
    /// What `request` asked for, before any fill reports on it.
    #[must_use]
    pub fn requested(
        mode: TradeMode,
        status: ReceiptStatus,
        order_id: Option<String>,
        request: &OrderRequest,
    ) -> Self {
        Self {
            mode,
            status,
            order_id,
            pair: venue_spelling(&request.pair),
            side: request.side,
            order_type: request.order_type,
            volume: request.volume,
            // A relative price is Kraken's to resolve, so the receipt reports none.
            price: request.price.and_then(Price::absolute),
        }
    }
}

/// The spelling the paper engine books, so `pair` keeps it across promotion. A
/// pair the parser does not know keeps the request's, uppercased, rather than
/// failing an order the venue already accepted.
fn venue_spelling(pair: &str) -> String {
    pair.parse::<VenuePair>()
        .map_or_else(|_| pair.to_uppercase(), |pair| pair.venue().to_owned())
}

/// One order command's receipt.
#[skip_serializing_none]
#[derive(Debug, Serialize)]
pub struct OrderReceipt {
    #[serde(flatten)]
    pub core: ReceiptCore,
    /// The raw venue response, verbatim — live mode only, never parsed into
    /// shape (prose fields like `descr` stay the venue's own).
    pub venue: Option<serde_json::Value>,
    /// The simulator's fill economics — paper mode only, honest paper shapes.
    pub paper: Option<PaperFill>,
    /// A live `--validate` only.
    #[serde(flatten)]
    pub cost: Option<CostOutcome>,
}

/// What a live `--validate` learned of the order's cost: published as `cost`
/// or as `cost_unavailable`, never both.
#[serde_with::serde_as]
#[derive(Debug, Serialize)]
pub enum CostOutcome {
    /// The order's fee and total as maker and as taker.
    #[serde(rename = "cost")]
    Estimated(kraken_fees::OrderCost),
    /// The error category of the read that failed.
    #[serde(rename = "cost_unavailable")]
    Unavailable(#[serde_as(as = "serde_with::DisplayFromStr")] kraken_core::ErrorCategory),
}

impl From<&Placement> for OrderReceipt {
    fn from(placement: &Placement) -> Self {
        let (core, paper) = match placement {
            Placement::Limit { order } => (
                ReceiptCore {
                    mode: TradeMode::Paper,
                    status: ReceiptStatus::Submitted,
                    order_id: Some(order.id.to_string()),
                    pair: order.pair.clone(),
                    side: order.side,
                    order_type: OrderType::Limit,
                    volume: order.volume,
                    price: Some(order.price),
                },
                None,
            ),
            Placement::Filled { trade } => (
                ReceiptCore {
                    mode: TradeMode::Paper,
                    status: ReceiptStatus::Filled,
                    order_id: Some(trade.order_id.to_string()),
                    pair: trade.pair.clone(),
                    side: trade.side,
                    order_type: placement.order_type().into(),
                    volume: trade.volume,
                    price: Some(trade.price),
                },
                Some(PaperFill {
                    trade_id: trade.id.to_string(),
                    fee: trade.fee,
                    cost: trade.cost,
                }),
            ),
        };
        Self {
            core,
            venue: None,
            paper,
            cost: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PaperFill {
    pub trade_id: String,
    #[serde(with = "rust_decimal::serde::str")]
    pub fee: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub cost: Decimal,
}

/// `paper buy`/`sell`'s receipt: an [`OrderReceipt`] in the simulator verbs'
/// own JSON, which predates it and stays published.
#[derive(Debug)]
pub struct PaperPlacement(pub Placement);

/// What `order cancel` and `paper cancel` closed.
#[derive(Debug)]
pub enum OrderCancelled {
    /// The one order the simulator closed, holding what it released.
    Simulated(PaperOrder),
    Venue(VenueCancel),
}

/// What `order cancel-all` and `paper cancel-all` closed.
#[derive(Debug)]
pub enum AllOrdersCancelled {
    /// How many open orders the simulator closed.
    Simulated(usize),
    Venue(VenueCancel),
}

/// How many cancels Kraken acknowledged, including any still pending.
#[skip_serializing_none]
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct CancelCount {
    pub count: u64,
    pub pending: Option<bool>,
}

impl CancelCount {
    #[must_use]
    pub fn confirmed_one(self) -> bool {
        self.count == 1 && self.pending != Some(true)
    }

    /// A user reference can match several orders; a count cannot identify them.
    #[must_use]
    pub fn confirms_exchange_order(self, id: &TxId) -> bool {
        self.confirmed_one() && is_exchange_order(id)
    }

    pub fn include(&mut self, other: Self) {
        self.count += other.count;
        self.pending = self.pending.max(other.pending);
    }
}

fn is_exchange_order(id: &TxId) -> bool {
    matches!(
        id.as_str().parse(),
        Ok(kraken_types::trade::CancelTarget::TxId(_))
    )
}

/// A cancel the real account's venue answered.
#[derive(Debug)]
pub enum VenueCancel {
    /// Venue totals for all selectors, plus the IDs confirmed canceled and
    /// the IDs the venue reported as already gone.
    Txids {
        totals: CancelCount,
        /// A count-only acknowledgement could refer to another order even when
        /// exactly one other selector was identified.
        has_count_only: bool,
        cancelled: Vec<TxId>,
        already_gone: Vec<TxId>,
    },
    /// One answer for the whole request: a count, and whether the cancels
    /// are still pending.
    Counted(CancelCount),
}

impl From<CancelCount> for VenueCancel {
    fn from(value: CancelCount) -> Self {
        Self::Counted(value)
    }
}

/// The simulator verbs' name for what happened, older than [`ReceiptStatus`].
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum PaperAction {
    LimitOrderPlaced,
    LimitOrderFilled,
    MarketOrderFilled,
    OrderCancelled,
    AllOrdersCancelled,
}

#[derive(Serialize)]
struct LimitPlacedJson<'a> {
    action: PaperAction,
    order_id: &'a OrderId,
    side: OrderSide,
    pair: &'a str,
    volume: Decimal,
    price: Decimal,
    mode: TradeMode,
}

#[derive(Serialize)]
struct FilledJson<'a> {
    action: PaperAction,
    trade_id: &'a FillId,
    order_id: &'a OrderId,
    side: OrderSide,
    pair: &'a str,
    volume: Decimal,
    price: Decimal,
    fee: Decimal,
    cost: Decimal,
    mode: TradeMode,
}

#[derive(Serialize)]
struct PaperCancelJson<'a> {
    action: PaperAction,
    order_id: &'a OrderId,
    pair: &'a str,
    side: OrderSide,
    released_amount: Decimal,
    released_asset: &'a str,
    mode: TradeMode,
}

#[derive(Serialize)]
struct PaperCancelAllJson {
    action: PaperAction,
    cancelled_count: usize,
    mode: TradeMode,
}

#[derive(Serialize)]
struct VenueTxidsJson<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    order_id: Option<&'a TxId>,
    #[serde(flatten)]
    totals: CancelCount,
    cancelled: Vec<&'a str>,
    already_gone_at_venue: Vec<&'a str>,
    mode: TradeMode,
}

#[derive(Serialize)]
struct VenueCountedJson {
    #[serde(flatten)]
    totals: CancelCount,
    mode: TradeMode,
}

impl Serialize for PaperPlacement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Placement::Limit { order } => LimitPlacedJson {
                action: PaperAction::LimitOrderPlaced,
                order_id: &order.id,
                side: order.side,
                pair: &order.pair,
                volume: order.volume,
                price: order.price,
                mode: TradeMode::Paper,
            }
            .serialize(serializer),
            Placement::Filled { trade } => FilledJson {
                action: match self.0.order_type() {
                    PaperOrderType::Market => PaperAction::MarketOrderFilled,
                    PaperOrderType::Limit => PaperAction::LimitOrderFilled,
                },
                trade_id: &trade.id,
                order_id: &trade.order_id,
                side: trade.side,
                pair: &trade.pair,
                volume: trade.volume,
                price: trade.price,
                fee: trade.fee,
                cost: trade.cost,
                mode: TradeMode::Paper,
            }
            .serialize(serializer),
        }
    }
}

impl Serialize for OrderCancelled {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Simulated(order) => PaperCancelJson {
                action: PaperAction::OrderCancelled,
                order_id: &order.id,
                pair: &order.pair,
                side: order.side,
                released_amount: order.reserved_amount,
                released_asset: &order.reserved_asset,
                mode: TradeMode::Paper,
            }
            .serialize(serializer),
            Self::Venue(venue) => venue.serialize(serializer),
        }
    }
}

impl Serialize for AllOrdersCancelled {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Simulated(count) => PaperCancelAllJson {
                action: PaperAction::AllOrdersCancelled,
                cancelled_count: *count,
                mode: TradeMode::Paper,
            }
            .serialize(serializer),
            Self::Venue(venue) => venue.serialize(serializer),
        }
    }
}

impl Serialize for VenueCancel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Txids {
                totals,
                has_count_only,
                cancelled,
                already_gone,
            } => VenueTxidsJson {
                order_id: match (cancelled.as_slice(), already_gone.as_slice()) {
                    ([id], []) | ([], [id]) if !has_count_only && is_exchange_order(id) => Some(id),
                    _ => None,
                },
                totals: *totals,
                cancelled: cancelled.iter().map(TxId::as_str).collect(),
                already_gone_at_venue: already_gone.iter().map(TxId::as_str).collect(),
                mode: TradeMode::Live,
            }
            .serialize(serializer),
            Self::Counted(totals) => VenueCountedJson {
                totals: *totals,
                mode: TradeMode::Live,
            }
            .serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_paper::spot::PaperTrade;
    use rust_decimal_macros::dec;

    fn json(value: &impl Serialize) -> String {
        serde_json::to_string(value).unwrap()
    }

    fn trade() -> PaperTrade {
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

    fn resting() -> PaperOrder {
        PaperOrder {
            id: "PAPER-00001".into(),
            pair: "BTCUSD".into(),
            base: "BTC".into(),
            quote: "USD".into(),
            side: OrderSide::Buy,
            volume: dec!(0.01),
            price: dec!(60000),
            order_type: PaperOrderType::Limit,
            reserved_asset: "USD".into(),
            reserved_amount: dec!(601.56),
            created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        }
    }

    fn filled(order_type: PaperOrderType) -> Placement {
        Placement::Filled {
            trade: PaperTrade {
                order_type: Some(order_type),
                ..trade()
            },
        }
    }

    /// The paper verbs' JSON is the published envelope: its keys, their order
    /// and the trailing `mode` are what agents parse, byte for byte.
    #[test]
    fn a_paper_market_fill_keeps_the_simulator_verbs_json() {
        let trade = PaperPlacement(filled(PaperOrderType::Market));
        assert_eq!(
            json(&trade),
            r#"{"action":"market_order_filled","trade_id":"PAPER-00002","order_id":"PAPER-00001","side":"buy","pair":"BTCUSD","volume":0.01,"price":70010,"fee":1.82026,"cost":700.1,"mode":"paper"}"#
        );
    }

    /// A limit the book already crossed fills at once, and still reports as the
    /// limit the agent sent, never as a market order.
    #[test]
    fn a_crossing_paper_limit_fill_names_itself_a_limit_in_the_simulator_verbs_json() {
        let trade = PaperPlacement(filled(PaperOrderType::Limit));
        assert_eq!(
            json(&trade),
            r#"{"action":"limit_order_filled","trade_id":"PAPER-00002","order_id":"PAPER-00001","side":"buy","pair":"BTCUSD","volume":0.01,"price":70010,"fee":1.82026,"cost":700.1,"mode":"paper"}"#
        );
    }

    #[test]
    fn a_crossing_paper_limit_fill_is_a_filled_limit_order_receipt() {
        let receipt = OrderReceipt::from(&filled(PaperOrderType::Limit));
        assert_eq!(
            json(&receipt),
            r#"{"mode":"paper","status":"filled","order_id":"PAPER-00001","pair":"BTCUSD","side":"buy","type":"limit","volume":"0.01","price":"70010","paper":{"trade_id":"PAPER-00002","fee":"1.82026","cost":"700.1"}}"#
        );
    }

    #[test]
    fn a_paper_limit_keeps_the_simulator_verbs_json() {
        let order = PaperPlacement(Placement::Limit { order: resting() });
        assert_eq!(
            json(&order),
            r#"{"action":"limit_order_placed","order_id":"PAPER-00001","side":"buy","pair":"BTCUSD","volume":0.01,"price":60000,"mode":"paper"}"#
        );
    }

    /// `order buy` in a paper workspace reports the same placement as the
    /// order verbs' receipt, fill economics in the `paper` block.
    #[test]
    fn a_paper_market_fill_is_a_filled_order_receipt() {
        let receipt = OrderReceipt::from(&filled(PaperOrderType::Market));
        assert_eq!(
            json(&receipt),
            r#"{"mode":"paper","status":"filled","order_id":"PAPER-00001","pair":"BTCUSD","side":"buy","type":"market","volume":"0.01","price":"70010","paper":{"trade_id":"PAPER-00002","fee":"1.82026","cost":"700.1"}}"#
        );
    }

    #[test]
    fn a_simulated_cancel_reports_what_it_released() {
        assert_eq!(
            json(&OrderCancelled::Simulated(resting())),
            r#"{"action":"order_cancelled","order_id":"PAPER-00001","pair":"BTCUSD","side":"buy","released_amount":601.56,"released_asset":"USD","mode":"paper"}"#
        );
    }

    #[test]
    fn a_simulated_sweep_reports_its_count() {
        assert_eq!(
            json(&AllOrdersCancelled::Simulated(2)),
            r#"{"action":"all_orders_cancelled","cancelled_count":2,"mode":"paper"}"#
        );
    }

    /// The txid lists are published even when empty: an agent reads
    /// `already_gone_at_venue: []` as "every txid was the venue's to cancel".
    #[test]
    fn a_venue_cancel_lists_every_txid_it_answered_for() {
        let cancel = VenueCancel::Txids {
            totals: CancelCount {
                count: 2,
                pending: None,
            },
            has_count_only: false,
            cancelled: vec![TxId::new("OA"), TxId::new("OB")],
            already_gone: Vec::new(),
        };
        assert_eq!(
            json(&OrderCancelled::Venue(cancel)),
            r#"{"count":2,"cancelled":["OA","OB"],"already_gone_at_venue":[],"mode":"live"}"#
        );
    }

    #[test]
    fn only_a_single_exchange_id_identifies_the_cancelled_order() {
        for (id, expected) in [
            ("OABC", Some("OABC")),
            ("SO123", Some("SO123")),
            ("42", None),
            ("-42", None),
        ] {
            let cancel = VenueCancel::Txids {
                totals: CancelCount {
                    count: 1,
                    pending: None,
                },
                has_count_only: false,
                cancelled: vec![TxId::new(id)],
                already_gone: vec![],
            };
            let output = serde_json::to_value(cancel).unwrap();
            assert_eq!(
                output.get("order_id").and_then(serde_json::Value::as_str),
                expected
            );
        }
    }

    #[test]
    fn a_single_already_gone_order_keeps_its_id_and_zero_cancellation_count() {
        let cancel = VenueCancel::Txids {
            totals: CancelCount {
                count: 0,
                pending: None,
            },
            has_count_only: false,
            cancelled: vec![],
            already_gone: vec![TxId::new("OABC")],
        };
        assert_eq!(
            serde_json::to_value(cancel).unwrap(),
            serde_json::json!({
                "order_id": "OABC", "count": 0, "cancelled": [], "already_gone_at_venue": ["OABC"],
                "mode": "live"
            })
        );
    }

    #[test]
    fn a_counted_venue_cancel_omits_an_unreported_pending() {
        let counted = |pending| {
            AllOrdersCancelled::Venue(VenueCancel::Counted(CancelCount { count: 3, pending }))
        };
        assert_eq!(json(&counted(None)), r#"{"count":3,"mode":"live"}"#);
        assert_eq!(
            json(&counted(Some(true))),
            r#"{"count":3,"pending":true,"mode":"live"}"#
        );
    }

    /// Paper and live report one spelling of a pair, so `pair` does not change
    /// when a strategy is promoted; an unknown pair keeps the request's.
    #[test]
    fn a_requested_receipt_carries_the_venue_spelling_of_its_pair() {
        let pair = |raw: &str| {
            let request = OrderRequest::new(raw, dec!(0.01), OrderSide::Buy);
            ReceiptCore::requested(TradeMode::Live, ReceiptStatus::Submitted, None, &request).pair
        };
        assert_eq!(pair("btc/usd"), "BTCUSD");
        assert_eq!(pair("not-a-pair"), "NOT-A-PAIR");
    }

    /// Kraken resolves a relative price itself, so no receipt claims one.
    #[test]
    fn a_requested_receipt_reports_only_an_absolute_price() {
        let price = |raw: &str| {
            let request = OrderRequest::new("BTCUSD", dec!(0.01), OrderSide::Buy)
                .order_type(OrderType::Limit)
                .price(raw.parse::<Price>().unwrap());
            ReceiptCore::requested(TradeMode::Live, ReceiptStatus::Submitted, None, &request).price
        };
        assert_eq!(price("50000"), Some(dec!(50000)));
        assert_eq!(price("+10"), None);
    }
}
