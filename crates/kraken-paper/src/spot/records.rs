//! The journal's persisted vocabulary: every type here is on the wire of
//! `events.jsonl`, so a field change is a format change.

use super::{DEFAULT_SLIPPAGE_RATE, FeeRates};
use crate::{FillId, OrderId, Quote, Rate};
use chrono::{DateTime, Utc};
use kraken_core::{OrderSide, PairVenue};
use kraken_types::{AssetCode, Legs, Symbol, SymbolError, VenuePair, current_code};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperConfig {
    #[serde(with = "rust_decimal::serde::str")]
    pub balance: Decimal,
    #[serde(deserialize_with = "current_code")]
    pub currency: String,
    #[serde(flatten)]
    pub fees: FeeRates,
    #[serde(default = "default_slippage_rate")]
    pub slippage_rate: Rate,
}

// Only recorded epochs can predate fee rates. A new SDK config requires them.
#[derive(Deserialize)]
#[serde(remote = "PaperConfig")]
struct JournaledEpoch {
    #[serde(with = "rust_decimal::serde::str")]
    balance: Decimal,
    #[serde(deserialize_with = "current_code")]
    currency: String,
    #[serde(flatten, deserialize_with = "super::fees::journaled")]
    fees: FeeRates,
    #[serde(default = "default_slippage_rate")]
    slippage_rate: Rate,
}

fn default_slippage_rate() -> Rate {
    DEFAULT_SLIPPAGE_RATE
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperOrder {
    pub id: OrderId,
    pub pair: String,
    #[serde(deserialize_with = "current_code")]
    pub base: String,
    #[serde(deserialize_with = "current_code")]
    pub quote: String,
    pub side: OrderSide,
    #[serde(with = "rust_decimal::serde::str")]
    pub volume: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub price: Decimal,
    pub order_type: PaperOrderType,
    #[serde(deserialize_with = "current_code")]
    pub reserved_asset: String,
    #[serde(with = "rust_decimal::serde::str")]
    pub reserved_amount: Decimal,
    pub created_at: DateTime<Utc>,
}

impl PaperOrder {
    /// A venue order in the journal's shape; a market order's fill price stays
    /// unknown until reconciliation sees the fill. It reserves its fee-free
    /// [`Legs::commitment`] at `valuation`, nothing for an unvalued buy.
    pub fn observed(
        id: OrderId,
        side: OrderSide,
        pair: &VenuePair,
        order_type: PaperOrderType,
        volume: Decimal,
        valuation: Option<Decimal>,
        created_at: DateTime<Utc>,
    ) -> Self {
        let symbol = pair.symbol();
        let legs = symbol.legs(side);
        Self {
            id,
            pair: pair.venue().to_owned(),
            base: symbol.base().to_owned(),
            quote: symbol.quote().to_owned(),
            side,
            volume,
            // A market order's valuation funds the reservation but must not
            // pose as the price it fills at; the journal records 0 for it.
            price: match order_type {
                PaperOrderType::Market => Decimal::ZERO,
                PaperOrderType::Limit => valuation.unwrap_or(Decimal::ZERO),
            },
            order_type,
            reserved_asset: legs.spent().to_owned(),
            reserved_amount: legs.commitment(volume, valuation).unwrap_or(Decimal::ZERO),
            created_at,
        }
    }

    /// The price this order rests at; `None` for a market order, whose
    /// recorded price is a placeholder.
    pub fn limit_price(&self) -> Option<Decimal> {
        match self.order_type {
            PaperOrderType::Limit => Some(self.price),
            PaperOrderType::Market => None,
        }
    }

    /// The settlement asset. Older journals stored the market suffix on the
    /// quote as well as the pair.
    pub fn quote_asset(&self) -> &str {
        settlement_quote(&self.quote, recorded_venue(&self.pair))
    }

    pub fn legs(&self) -> Legs<'_> {
        Legs::new(self.side, &self.base, self.quote_asset())
    }

    /// The market this order rests on, read from its booked legs: a slashless
    /// spelling (`XRPRLUSD`) cannot be split again, its legs can.
    pub fn symbol(&self) -> std::result::Result<Symbol, SymbolError> {
        recorded_symbol(&self.pair, &self.base, &self.quote)
    }

    /// Whether `quote` fills this resting order — the engine's one crossing
    /// rule, shared with explain-pnl's recorded-stream counterfactual so the
    /// two can never drift.
    pub fn crosses(&self, quote: &Quote) -> bool {
        quote.crosses(self.side, self.price)
    }
}

/// Money rides the digit-exact string wire wherever this type serializes —
/// see [`AccountEvent`] for why the journal payloads carry it everywhere.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperTrade {
    pub id: FillId,
    pub order_id: OrderId,
    pub pair: String,
    #[serde(deserialize_with = "current_code")]
    pub base: String,
    #[serde(deserialize_with = "current_code")]
    pub quote: String,
    pub side: OrderSide,
    #[serde(with = "rust_decimal::serde::str")]
    pub volume: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub price: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub fee: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub cost: Decimal,
    pub filled_at: DateTime<Utc>,
    /// The raw top of book the fill met, before slippage. For a limit fill,
    /// the quote at fill *detection*, which can lag the moment the market
    /// first crossed. `None`: a legacy trade, or no valid quote at fill time.
    pub reference_quote: Option<Quote>,
    /// `Limit` for a limit that crossed on placement, the one fill no
    /// `OrderSubmitted` names the type of. `None` keeps every other fill's
    /// journal line as it was: a market fill, or a resting order's fill.
    pub order_type: Option<PaperOrderType>,
}

impl PaperTrade {
    /// The executed market, reconstructed from its booked assets and venue.
    pub fn symbol(&self) -> std::result::Result<Symbol, SymbolError> {
        recorded_symbol(&self.pair, &self.base, &self.quote)
    }

    pub fn legs(&self) -> Legs<'_> {
        Legs::new(self.side, &self.base, &self.quote)
    }
}

/// Snapshot balances keyed by today's codes, as [`current_code`] reads a leg.
fn current_balances<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, Decimal>, D::Error> {
    let balances: BTreeMap<String, Decimal> =
        serde_with::As::<BTreeMap<serde_with::Same, serde_with::DisplayFromStr>>::deserialize(d)?;
    Ok(balances
        .into_iter()
        .map(|(asset, amount)| (AssetCode::from_wire(&asset).into(), amount))
        .collect())
}

fn recorded_venue(pair: &str) -> PairVenue {
    PairVenue::split_qualified(pair).map_or(PairVenue::International, |(_, venue)| venue)
}

fn settlement_quote(quote: &str, venue: PairVenue) -> &str {
    quote.strip_suffix(venue.suffix()).unwrap_or(quote)
}

fn recorded_symbol(
    pair: &str,
    base: &str,
    quote: &str,
) -> std::result::Result<Symbol, SymbolError> {
    let venue = recorded_venue(pair);
    let quote = settlement_quote(quote, venue);
    Symbol::from_wire(&format!("{base}/{quote}{}", venue.suffix()))
}

/// One journal record. State events carry outputs, not formulas, with money
/// as digit-exact strings, so an old journal folds exactly; `Command` and
/// `OrderRejected` are observational and write money as JSON numbers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AccountEvent {
    Initialized(#[serde(deserialize_with = "JournaledEpoch::deserialize")] PaperConfig),
    Reset(#[serde(deserialize_with = "JournaledEpoch::deserialize")] PaperConfig),
    OrderSubmitted {
        order: PaperOrder,
    },
    OrderFilled {
        trade: PaperTrade,
    },
    OrderCancelled {
        order: PaperOrder,
    },
    /// Releases a terminal order's reserved funds without booking an execution.
    OrderReservationReleased {
        order_id: OrderId,
    },
    Command(CommandEntry),
    OrderRejected(OrderRejection),
    /// A live journal's first epoch: the venue's balances when the mirror
    /// first attached.
    Attached(VenueSnapshot),
    /// The venue's balances closing a reconciliation window, adopted whole:
    /// in live mode the venue is the truth.
    Reconciled(VenueSnapshot),
    /// The fill source changing at a promotion. Folds to nothing (the reset
    /// beside it does the accounting); it marks where simulated history ends.
    FillSourceChanged {
        from: FillSource,
        to: FillSource,
    },
    /// An event kind this build doesn't know — written by a newer build.
    #[serde(other)]
    Unknown,
}

/// Whether the fills recorded after this point were simulated or executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillSource {
    /// The local simulator, priced off live or recorded market data.
    Simulated,
    /// The venue: every fill is a real execution reconciled by txid.
    Venue,
}

/// A scoring window's opening equity, currency and rates, frozen at
/// window-open: the epoch that set them lies before the window, so this is
/// the only place a window can recover them.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowAnchor {
    #[serde_as(as = "serde_with::DisplayFromStr")]
    pub equity: Decimal,
    #[serde(deserialize_with = "current_code")]
    pub currency: String,
    #[serde(flatten)]
    pub fees: FeeRates,
    pub slippage_rate: Rate,
}

/// Per-asset balances as the venue reported them, digit-exact on the wire.
/// `complete: false` marks a snapshot the venue fetch could not fill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenueSnapshot {
    #[serde(
        serialize_with = "serde_with::As::<BTreeMap<serde_with::Same, \
                          serde_with::DisplayFromStr>>::serialize",
        deserialize_with = "current_balances"
    )]
    pub balances: BTreeMap<String, Decimal>,
    pub complete: bool,
    /// `Some` only on a window-opening snapshot; a live mirror has none (a
    /// real account has a fee tier, not a rate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<WindowAnchor>,
}

impl VenueSnapshot {
    /// What a fetch the venue never answered records: no balances, disclosed
    /// as incomplete rather than read as an empty account.
    pub fn unread() -> Self {
        Self {
            balances: BTreeMap::new(),
            complete: false,
            anchor: None,
        }
    }
}

/// The audit of one command: allowlisted typed args, the outcome, and the
/// balances after. The closed field set keeps free-form prose (`--reason`)
/// out of the log.
#[skip_serializing_none]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommandEntry {
    pub name: String,
    pub pair: Option<String>,
    pub side: Option<OrderSide>,
    pub volume: Option<Decimal>,
    pub order_type: Option<String>,
    pub price: Option<Decimal>,
    pub order_id: Option<String>,
    pub balance: Option<Decimal>,
    pub currency: Option<String>,
    pub maker_fee_rate: Option<Decimal>,
    pub taker_fee_rate: Option<Decimal>,
    /// 0.5.x audited one rate for both roles; kept so its lines read back
    /// whole.
    pub fee_rate: Option<Decimal>,
    pub slippage_rate: Option<Decimal>,
    /// Ids the command produced, or the stable error category it failed with.
    pub outcome: CommandOutcome,
    /// Balances after the command (unchanged balances on failure).
    pub balances: Option<BTreeMap<String, Decimal>>,
    /// Set only on the session start and stop markers: a trade belongs to a
    /// session by its position between them, never by a stamp.
    pub session: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum CommandOutcome {
    Ok {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        order_ids: Vec<OrderId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        trade_ids: Vec<FillId>,
    },
    Err {
        category: String,
    },
}

impl Default for CommandOutcome {
    fn default() -> Self {
        Self::Ok {
            order_ids: Vec::new(),
            trade_ids: Vec::new(),
        }
    }
}

/// An order the engine refused — the only durable trace a rejection leaves.
/// Carries the request shape and the error *category*, never the message
/// (engine messages embed balance figures as free text).
#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderRejection {
    pub side: OrderSide,
    pub pair: String,
    pub volume: Decimal,
    pub price: Option<Decimal>,
    pub category: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum PaperOrderType {
    Market,
    Limit,
}

/// An order type the spot engine does not trade. The text is a pinned
/// agent-retry contract. → envelope `validation`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Invalid order type '{0}'. Must be 'market' or 'limit'.")]
pub struct UnknownOrderType(pub String);

impl UnknownOrderType {
    pub fn category(&self) -> kraken_core::ErrorCategory {
        kraken_core::ErrorCategory::Validation
    }
}

/// The mirror books every venue type but market at its limit: a stop or
/// take-profit rests at its trigger price until reconciliation folds its fill.
impl From<kraken_core::OrderType> for PaperOrderType {
    fn from(order_type: kraken_core::OrderType) -> Self {
        use kraken_core::OrderType;
        match order_type {
            OrderType::Market => Self::Market,
            OrderType::Limit
            | OrderType::Iceberg
            | OrderType::StopLoss
            | OrderType::StopLossLimit
            | OrderType::TakeProfit
            | OrderType::TakeProfitLimit
            | OrderType::TrailingStop
            | OrderType::TrailingStopLimit
            | OrderType::SettlePosition => Self::Limit,
        }
    }
}

impl From<PaperOrderType> for kraken_core::OrderType {
    fn from(order_type: PaperOrderType) -> Self {
        match order_type {
            PaperOrderType::Market => Self::Market,
            PaperOrderType::Limit => Self::Limit,
        }
    }
}

impl std::str::FromStr for PaperOrderType {
    type Err = UnknownOrderType;

    fn from_str(raw: &str) -> std::result::Result<Self, UnknownOrderType> {
        if raw.eq_ignore_ascii_case("limit") {
            Ok(Self::Limit)
        } else if raw.eq_ignore_ascii_case("market") {
            Ok(Self::Market)
        } else {
            Err(UnknownOrderType(raw.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_historical_epochs_decode_missing_fee_terms() {
        assert!(
            serde_json::from_str::<PaperConfig>(r#"{"balance":"1000","currency":"USD"}"#).is_err()
        );
        let rate = Rate::try_from(rust_decimal_macros::dec!(0.0026)).unwrap();
        for name in ["initialized", "reset"] {
            let event = serde_json::json!({"event": name, "balance":"1000", "currency":"USD"});
            let (AccountEvent::Initialized(config) | AccountEvent::Reset(config)) =
                serde_json::from_value(event).unwrap()
            else {
                panic!("expected a funding epoch");
            };
            assert_eq!(config.fees, FeeRates::flat(rate));
        }
    }

    /// An SDK config written with `XDG` before it read as `DOGE`.
    #[test]
    fn a_config_written_under_an_old_code_reads_under_todays() {
        let config =
            r#"{"balance":"1000","currency":"XDG","maker_fee_rate":"0","taker_fee_rate":"0"}"#;
        assert_eq!(
            serde_json::from_str::<PaperConfig>(config)
                .unwrap()
                .currency,
            "DOGE"
        );
    }

    /// A venue snapshot, and the window it opens, from before `XDG` read as
    /// `DOGE`.
    #[test]
    fn a_snapshot_written_under_an_old_code_reads_under_todays() {
        let snapshot: VenueSnapshot = serde_json::from_str(
            r#"{"balances":{"XDG":"100","ZUSD":"5.0"},"complete":true,"anchor":{"equity":"100",
            "currency":"XDG","maker_fee_rate":"0","taker_fee_rate":"0","slippage_rate":"0"}}"#,
        )
        .unwrap();
        let assets: Vec<_> = snapshot.balances.keys().map(String::as_str).collect();
        assert_eq!(assets, ["DOGE", "USD"]);
        assert_eq!(snapshot.anchor.as_ref().unwrap().currency, "DOGE");
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap()["balances"]["USD"],
            "5.0"
        );
    }

    #[test]
    fn an_order_type_parses_in_any_case_and_prints_lowercase() {
        for (raw, parsed) in [
            ("LIMIT", PaperOrderType::Limit),
            ("Market", PaperOrderType::Market),
        ] {
            let order_type = raw.parse::<PaperOrderType>().unwrap();
            assert_eq!(order_type, parsed);
            assert_eq!(order_type.to_string(), raw.to_lowercase());
        }
    }

    /// A trade from before reference quotes reads back as unquoted; a quoted
    /// one keeps its book across the wire.
    #[test]
    fn a_trade_round_trips_with_or_without_its_reference_quote() {
        let legacy = r#"{"id":"PAPER-00002","order_id":"PAPER-00001","pair":"BTCUSD","base":"BTC",
            "quote":"USD","side":"buy","volume":"0.1","price":"50000.0","fee":"13.0",
            "cost":"5000.0","filled_at":"2026-01-01T00:00:00Z"}"#;
        let mut trade: PaperTrade = serde_json::from_str(legacy).unwrap();
        assert_eq!(trade.reference_quote, None);
        trade.reference_quote = Quote::checked(
            rust_decimal_macros::dec!(50_000),
            rust_decimal_macros::dec!(49_900),
        );
        let wire = serde_json::to_string(&trade).unwrap();
        assert_eq!(serde_json::from_str::<PaperTrade>(&wire).unwrap(), trade);
    }

    /// A journal line from before fills carried their order type loads
    /// untyped and writes back byte for byte; a crossing limit keeps its type.
    #[test]
    fn a_trade_round_trips_with_or_without_its_order_type() {
        let legacy = r#"{"id":"PAPER-00002","order_id":"PAPER-00001","pair":"BTCUSD","base":"BTC","quote":"USD","side":"buy","volume":"0.1","price":"50000.0","fee":"13.0","cost":"5000.0","filled_at":"2026-01-01T00:00:00Z"}"#;
        let mut trade: PaperTrade = serde_json::from_str(legacy).unwrap();
        assert_eq!(trade.order_type, None);
        assert_eq!(serde_json::to_string(&trade).unwrap(), legacy);

        trade.order_type = Some(PaperOrderType::Limit);
        let wire = serde_json::to_string(&trade).unwrap();
        assert!(wire.ends_with(r#""order_type":"limit"}"#), "{wire}");
        assert_eq!(serde_json::from_str::<PaperTrade>(&wire).unwrap(), trade);
    }

    fn observed(
        side: OrderSide,
        order_type: PaperOrderType,
        volume: &str,
        valuation: Option<&str>,
    ) -> PaperOrder {
        PaperOrder::observed(
            OrderId::from("OTXID-000000-0001"),
            side,
            &"BTC/USD".parse().unwrap(),
            order_type,
            volume.parse().unwrap(),
            valuation.map(|price| price.parse().unwrap()),
            DateTime::UNIX_EPOCH,
        )
    }

    /// A resting venue order commits the workspace's own funds; only an
    /// unpriceable buy commits nothing, since a sell commits its own volume.
    #[test]
    fn a_resting_order_commits_its_funding_asset() {
        let reserved = |order: PaperOrder| (order.reserved_asset, order.reserved_amount);
        let dec = |raw: &str| raw.parse::<Decimal>().unwrap();
        let limit = PaperOrderType::Limit;
        assert_eq!(
            reserved(observed(OrderSide::Buy, limit, "0.001", Some("30000"))),
            ("USD".to_owned(), dec("30"))
        );
        assert_eq!(
            reserved(observed(OrderSide::Sell, limit, "0.0005", Some("99000"))),
            ("BTC".to_owned(), dec("0.0005"))
        );
        let market = PaperOrderType::Market;
        assert_eq!(
            reserved(observed(OrderSide::Buy, market, "0.001", None)).1,
            Decimal::ZERO,
            "an unpriceable buy commits nothing"
        );
        assert_eq!(
            reserved(observed(OrderSide::Sell, market, "0.001", None)),
            ("BTC".to_owned(), dec("0.001")),
            "an unpriced sell still commits its volume"
        );
    }

    /// The ask a market order was admitted at funds its reservation, never
    /// its price.
    #[test]
    fn a_market_order_has_no_limit_price_whatever_it_was_valued_at() {
        let order = observed(
            OrderSide::Buy,
            PaperOrderType::Market,
            "0.001",
            Some("60000"),
        );
        assert_eq!(order.limit_price(), None);
        assert_eq!(order.reserved_amount, "60".parse::<Decimal>().unwrap());
    }

    /// Only a market order rests unpriced; every other venue type books at
    /// its limit.
    #[test]
    fn only_a_venue_market_order_mirrors_as_market() {
        use kraken_core::OrderType;
        assert_eq!(
            PaperOrderType::from(OrderType::Market),
            PaperOrderType::Market
        );
        for resting in [
            OrderType::Limit,
            OrderType::StopLoss,
            OrderType::TakeProfitLimit,
            OrderType::TrailingStop,
        ] {
            assert_eq!(PaperOrderType::from(resting), PaperOrderType::Limit);
        }
    }

    /// The refusal text is what an agent retries on, so it stays byte-stable.
    #[test]
    fn an_unknown_order_type_is_refused_with_the_pinned_text() {
        let err = "stop-loss".parse::<PaperOrderType>().unwrap_err();
        assert_eq!(
            err.to_string(),
            "Invalid order type 'stop-loss'. Must be 'market' or 'limit'."
        );
    }
}
