//! The typed channel-data frame: one shared envelope around a channel-tagged
//! payload, mirroring the reply side's `MethodResult`.

use super::{
    super::channel::{Channel, SubscribableChannel},
    balances::BalanceData,
    book::BookData,
    envelope::MessageType,
    executions::ExecutionData,
    instrument::InstrumentData,
    level3::Level3Data,
    ohlc::OhlcData,
    status::StatusData,
    ticker::TickerData,
    trade::TradeData,
};
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

/// A strictly-typed, parsed channel-data frame: the shared `{channel, type,
/// data, sequence?}` envelope, with the channel-tagged payload flattened in so
/// a frame serializes back to its natural wire shape. Account channels carry a
/// `sequence`; market channels do not. Unknown top-level fields are ignored so
/// the payload stays the single source of truth.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelMessage {
    #[serde(flatten)]
    pub body: ChannelData,
    #[serde(rename = "type")]
    pub message_type: MessageType,
    pub sequence: Option<u64>,
}

/// The wire `channel` name paired with its `data` payload — serde dispatches on
/// the frame's own `channel` field, so the channel names its payload schema and
/// a payload that no longer deserializes is a hard error: protocol drift
/// surfaces loud, per frame, instead of flowing on mistyped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "channel", content = "data", rename_all = "lowercase")]
pub enum ChannelData {
    Ticker(Vec<TickerData>),
    Trade(Vec<TradeData>),
    Book(Vec<BookData>),
    Ohlc(Vec<OhlcData>),
    /// The one object-shaped payload: a single reference-data catalogue, not
    /// entries.
    Instrument(InstrumentData),
    Executions(Vec<ExecutionData>),
    Balances(Vec<BalanceData>),
    Level3(Vec<Level3Data>),
    Status(Vec<StatusData>),
}

impl ChannelMessage {
    /// Decode a raw frame string — a test/diagnostic convenience over the full
    /// classifier ([`Inbound`](crate::Inbound)'s `FromStr`). `None` for
    /// anything that is not a channel-data frame.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.parse::<crate::Inbound>() {
            Ok(crate::Inbound::Channel(message)) => Some(message),
            _ => None,
        }
    }

    /// The wire channel this frame belongs to.
    pub fn channel(&self) -> Channel {
        self.body.channel()
    }

    /// Whether this is a `snapshot` frame — the initial backfill the server
    /// replays on subscribe and on every reconnect — rather than a live
    /// `update`. Snapshot timestamps describe historical data, so the live
    /// monitor excludes them from latency measurement.
    pub fn is_snapshot(&self) -> bool {
        self.message_type == MessageType::Snapshot
    }

    /// One representative event instant for the frame — see
    /// [`ChannelData::event_ts`] for the rule. `None` when the payload
    /// carries no per-entry event time.
    pub fn event_ts(&self) -> Option<&str> {
        self.body.event_ts()
    }
}

impl ChannelData {
    /// Whether any enum-typed field in this payload decoded through an
    /// `Unknown` fallback — vocabulary Kraken added after this crate's
    /// catalogue was pinned. The drift-observability hook: the connection
    /// actor warns on it, so tolerated growth is still logged, never
    /// silent. Each payload walks its own vocabulary; a new `Unknown`
    /// fallback must join its payload's walk.
    pub fn has_unknown_vocabulary(&self) -> bool {
        match self {
            Self::Ticker(_) | Self::Trade(_) | Self::Book(_) | Self::Ohlc(_) => false,
            Self::Instrument(data) => data.has_unknown_vocabulary(),
            Self::Balances(entries) => entries.iter().any(BalanceData::has_unknown_vocabulary),
            Self::Executions(entries) => entries.iter().any(ExecutionData::has_unknown_vocabulary),
            Self::Level3(entries) => entries.iter().any(Level3Data::has_unknown_vocabulary),
            Self::Status(entries) => entries.iter().any(StatusData::has_unknown_vocabulary),
        }
    }

    /// The wire channel this payload belongs to — the one payload → channel
    /// mapping.
    pub fn channel(&self) -> Channel {
        use SubscribableChannel as Sub;
        match self {
            Self::Ticker(_) => Channel::Subscribable(Sub::Ticker),
            Self::Trade(_) => Channel::Subscribable(Sub::Trade),
            Self::Book(_) => Channel::Subscribable(Sub::Book),
            Self::Ohlc(_) => Channel::Subscribable(Sub::Ohlc),
            Self::Instrument(_) => Channel::Subscribable(Sub::Instrument),
            Self::Executions(_) => Channel::Subscribable(Sub::Executions),
            Self::Balances(_) => Channel::Subscribable(Sub::Balances),
            Self::Level3(_) => Channel::Subscribable(Sub::Level3),
            Self::Status(_) => Channel::Status,
        }
    }

    /// One representative event instant for a payload whose entries each carry
    /// their own: the *last* entry's timestamp, RFC3339 as delivered (candles
    /// fall back per [`OhlcData::event_ts`]). The choice of entry is this
    /// crate's convention, not a wire guarantee — defined once so every
    /// consumer that needs a single instant per frame agrees on it. Only the
    /// four market channels are read; every other payload is `None`.
    pub fn event_ts(&self) -> Option<&str> {
        match self {
            Self::Ticker(entries) => entries.last().map(|t| t.timestamp.as_str()),
            Self::Trade(entries) => entries.last().map(|t| t.timestamp.as_str()),
            Self::Book(entries) => entries.last().map(|b| b.timestamp.as_str()),
            Self::Ohlc(entries) => entries.last().map(OhlcData::event_ts),
            Self::Instrument(_)
            | Self::Executions(_)
            | Self::Balances(_)
            | Self::Level3(_)
            | Self::Status(_) => None,
        }
    }

    /// Rewrite, on every entry, the stamp [`event_ts`](Self::event_ts) reads; a
    /// payload it reads none from is left as it is.
    pub fn rewrite_event_ts(&mut self, mut rewrite: impl FnMut(&mut String)) {
        match self {
            Self::Ticker(entries) => entries.iter_mut().for_each(|t| rewrite(&mut t.timestamp)),
            Self::Trade(entries) => entries.iter_mut().for_each(|t| rewrite(&mut t.timestamp)),
            Self::Book(entries) => entries.iter_mut().for_each(|b| rewrite(&mut b.timestamp)),
            Self::Ohlc(entries) => entries.iter_mut().for_each(|c| rewrite(c.event_ts_mut())),
            Self::Instrument(_)
            | Self::Executions(_)
            | Self::Balances(_)
            | Self::Level3(_)
            | Self::Status(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            executions::{ExecType, LiquidityIndicator, OrderStatus},
            level3::Level3Event,
            status::SystemStatus,
        },
        *,
    };
    use crate::PriceType;
    use rust_decimal::Decimal;
    use serde_json::Value;

    /// Decode `raw` and pin the round trip: the typed frame must re-serialize
    /// to the captured wire value. An `Unknown` token re-serializes as
    /// `"unknown"`, so a pass also proves every token is known.
    fn round_trips(raw: &str) -> ChannelMessage {
        let msg = ChannelMessage::parse(raw).expect("frame decodes");
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            plain_digits(serde_json::from_str::<Value>(raw).unwrap()),
            "typed frame must re-serialize to the captured wire value"
        );
        msg
    }

    /// Kraken writes some numbers in exponent form (`1e-08`), which a typed
    /// frame republishes as plain digits (`0.00000001`).
    fn plain_digits(value: Value) -> Value {
        match value {
            Value::Number(number) if number.as_str().contains(['e', 'E']) => {
                serde_json::to_value(number.as_str().parse::<Decimal>().unwrap()).unwrap()
            }
            Value::Array(items) => Value::Array(items.into_iter().map(plain_digits).collect()),
            Value::Object(fields) => Value::Object(
                fields
                    .into_iter()
                    .map(|(key, field)| (key, plain_digits(field)))
                    .collect(),
            ),
            other => other,
        }
    }

    #[test]
    fn parses_trade_into_typed_variant() {
        let raw = r#"{"channel":"trade","type":"update","data":[{
            "symbol":"BTC/USD","side":"buy","price":50000.1,"qty":0.5,
            "ord_type":"market","trade_id":42,"timestamp":"2026-01-01T00:00:00.000000Z"}]}"#;
        let ChannelData::Trade(data) = round_trips(raw).body else {
            panic!("expected Trade");
        };
        assert_eq!(data[0].price, "50000.1".parse().unwrap());
    }

    #[test]
    fn ticker_round_trips_the_captured_wire_shape() {
        // Field set as delivered live by wss://ws.kraken.com/v2 (2026-07).
        let raw = r#"{"channel":"ticker","type":"update","data":[{
            "symbol":"BTC/USD","bid":62710.4,"bid_qty":0.01,"ask":62710.5,
            "ask_qty":0.93111634,"last":62710.9,"volume":1691.31962925,"vwap":62538.9,
            "low":61700.0,"high":63200.0,"change":220.1,"change_pct":0.35,
            "timestamp":"2026-07-09T17:20:01.123456Z"}]}"#;
        let ChannelData::Ticker(data) = round_trips(raw).body else {
            panic!("expected Ticker");
        };
        assert_eq!(data[0].bid, "62710.4".parse().unwrap());
        assert_eq!(data[0].change_pct, "0.35".parse().unwrap());
    }

    #[test]
    fn book_update_round_trips_including_the_checksum() {
        // A checksummed update with a qty-0 removal level — both must survive the
        // round trip byte-exactly or checksum verification breaks downstream.
        let raw = r#"{"channel":"book","type":"update","data":[{
            "symbol":"BTC/USD",
            "bids":[{"price":62710.4,"qty":0.01},{"price":62709.1,"qty":0.0}],
            "asks":[{"price":62710.5,"qty":0.93111634}],
            "checksum":1361442827,"timestamp":"2026-07-09T17:20:01.123456Z"}]}"#;
        let ChannelData::Book(data) = round_trips(raw).body else {
            panic!("expected Book");
        };
        assert_eq!(data[0].checksum, 1_361_442_827);
        assert_eq!(data[0].bids[1].qty, "0".parse().unwrap());
    }

    #[test]
    fn ohlc_round_trips_with_and_without_the_deprecated_timestamp() {
        // https://docs.kraken.com/api/docs/websocket-v2/ohlc — `timestamp` is
        // deprecated wire-side; both shapes must round-trip.
        let with = r#"{"channel":"ohlc","type":"update","data":[{
            "symbol":"BTC/USD","open":62500.0,"high":62800.5,"low":62400.1,
            "close":62710.9,"vwap":62538.9,"trades":314,"volume":42.5,
            "interval_begin":"2026-07-09T17:15:00.000000Z","interval":5,
            "timestamp":"2026-07-09T17:20:00.000000Z"}]}"#;
        let ChannelData::Ohlc(data) = round_trips(with).body else {
            panic!("expected Ohlc");
        };
        assert_eq!(data[0].trades, 314);

        let without = r#"{"channel":"ohlc","type":"update","data":[{
            "symbol":"BTC/USD","open":62500.0,"high":62800.5,"low":62400.1,
            "close":62710.9,"vwap":62538.9,"trades":314,"volume":42.5,
            "interval_begin":"2026-07-09T17:15:00.000000Z","interval":5}]}"#;
        let ChannelData::Ohlc(data) = round_trips(without).body else {
            panic!("expected Ohlc");
        };
        assert_eq!(data[0].timestamp, None);
    }

    fn candle(timestamp: Option<&str>) -> ChannelData {
        let timestamp = timestamp.map_or(String::new(), |ts| format!(r#","timestamp":"{ts}""#));
        let raw = format!(
            r#"{{"channel":"ohlc","type":"update","data":[{{"symbol":"BTC/USD","open":1.0,
            "high":1.0,"low":1.0,"close":1.0,"vwap":1.0,"trades":1,"volume":1.0,
            "interval_begin":"BEGIN","interval":5{timestamp}}}]}}"#
        );
        ChannelMessage::parse(&raw).expect("candle decodes").body
    }

    #[test]
    fn rewriting_a_candle_without_timestamp_moves_its_interval_begin() {
        let mut body = candle(None);
        body.rewrite_event_ts(|stamp| *stamp = "REWRITTEN".into());
        assert_eq!(body.event_ts(), Some("REWRITTEN"));
        let ChannelData::Ohlc(data) = body else {
            panic!("expected Ohlc");
        };
        assert_eq!(data[0].timestamp, None, "no timestamp is invented");
    }

    #[test]
    fn rewriting_a_candle_with_timestamp_keeps_its_interval_begin() {
        let mut body = candle(Some("STAMP"));
        body.rewrite_event_ts(|stamp| *stamp = "REWRITTEN".into());
        assert_eq!(body.event_ts(), Some("REWRITTEN"));
        let ChannelData::Ohlc(data) = body else {
            panic!("expected Ohlc");
        };
        assert_eq!(data[0].interval_begin, "BEGIN");
    }

    #[test]
    fn payloads_without_an_event_time_are_not_rewritten() {
        let raw = r#"{"channel":"executions","type":"update","data":[
            {"order_id":"O1","exec_type":"trade","timestamp":"T1"}],"sequence":1}"#;
        let mut body = ChannelMessage::parse(raw).expect("frame decodes").body;
        let before = body.clone();
        body.rewrite_event_ts(|stamp| *stamp = "REWRITTEN".into());
        assert_eq!(body, before);
    }

    #[test]
    fn decodes_instrument_reference_data() {
        let raw = r#"{"channel":"instrument","type":"snapshot","data":{
            "assets":[{"id":"USD","status":"enabled","precision":4,"precision_display":2,
                "borrowable":true,"collateral_value":1.0,"margin_rate":0.015}],
            "pairs":[{"symbol":"BTC/USD","base":"BTC","quote":"USD","status":"online",
                "qty_precision":8,"qty_increment":1e-08,"price_precision":1,"cost_precision":5,
                "marginable":true,"has_index":true,"cost_min":0.5,"margin_initial":0.2,
                "position_limit_long":250,"position_limit_short":200,"tick_size":0.1,
                "price_increment":0.1,"qty_min":0.0001}]}}"#;
        let ChannelData::Instrument(data) = round_trips(raw).body else {
            panic!("expected Instrument");
        };
        assert_eq!(data.assets[0].id, "USD");
        assert_eq!(data.pairs[0].symbol, "BTC/USD");
    }

    #[test]
    fn decodes_execution_trade_event() {
        let raw = r#"{"channel":"executions","type":"update","data":[{
            "order_id":"OK4GJX-KSTLS-7DZZO5","order_userref":3,"exec_id":"TGBB7L-HT5LX-J3BZ4A",
            "exec_type":"trade","trade_id":62887576,"symbol":"BTC/USD","side":"sell",
            "last_qty":0.005,"last_price":26599.9,"liquidity_ind":"t","cost":132.9995,
            "order_type":"limit","timestamp":"2023-09-22T10:33:05.709993Z",
            "order_status":"partially_filled","cum_qty":0.005,"cum_cost":132.9995,
            "avg_price":26599.9,"fee_usd_equiv":0.3458,
            "fees":[{"asset":"USD","qty":0.3458}]}],"sequence":10}"#;
        let msg = round_trips(raw);
        assert_eq!(msg.sequence, Some(10));
        let ChannelData::Executions(data) = msg.body else {
            panic!("expected Executions");
        };
        assert_eq!(data[0].exec_type, ExecType::Trade);
        assert_eq!(data[0].order_status, Some(OrderStatus::PartiallyFilled));
        assert_eq!(data[0].liquidity_ind, Some(LiquidityIndicator::Taker));
        assert_eq!(data[0].last_price, Some("26599.9".parse().unwrap()));
    }

    #[test]
    fn decodes_execution_pending_new_event() {
        let raw = r#"{"channel":"executions","type":"update","data":[{
            "order_id":"OK4GJX-KSTLS-7DZZO5","order_userref":3,"symbol":"BTC/USD",
            "order_qty":0.005,"cum_cost":0.0,"time_in_force":"GTC",
            "exec_type":"pending_new","side":"sell","order_type":"limit",
            "limit_price_type":"static","limit_price":26500.0,"stop_price":0.0,
            "order_status":"pending_new","fee_usd_equiv":0.0,"fee_ccy_pref":"fciq",
            "timestamp":"2023-09-22T10:33:05.709950Z"}],"sequence":8}"#;
        let ChannelData::Executions(data) = round_trips(raw).body else {
            panic!("expected Executions");
        };
        assert_eq!(data[0].exec_type, ExecType::PendingNew);
        assert_eq!(data[0].order_status, Some(OrderStatus::PendingNew));
        assert_eq!(data[0].limit_price_type, Some(PriceType::Static));
    }

    #[test]
    fn decodes_balance_ledger_update() {
        let raw = r#"{"channel":"balances","type":"update","data":[{
            "ledger_id":"AAICKV-NMQSR-ZO5IJD","ref_id":"AGBB7L-HT5LX-J3BB4A",
            "timestamp":"2023-09-22T10:33:05.710082Z","type":"trade","asset":"BTC",
            "asset_class":"currency","category":"trade","wallet_type":"spot",
            "wallet_id":"main","amount":-0.005,"fee":0.0,"balance":0.005}],"sequence":9}"#;
        let ChannelData::Balances(data) = round_trips(raw).body else {
            panic!("expected Balances");
        };
        assert_eq!(data[0].asset, "BTC");
        assert_eq!(data[0].amount, Some("-0.005".parse().unwrap()));
        assert_eq!(
            data[0].event_type,
            Some(super::super::balances::LedgerEntryType::Trade)
        );
    }

    #[test]
    fn decodes_level3_order_events() {
        let raw = r#"{"channel":"level3","type":"update","data":[{
            "checksum":2841398499,"symbol":"MATIC/USD","bids":[],
            "asks":[{"event":"delete","order_id":"OOIATY-6EIWY-ACVIUN",
                "limit_price":0.5636,"order_qty":302.89736033,
                "timestamp":"2023-10-06T18:21:00.097010033Z"}]}]}"#;
        let ChannelData::Level3(data) = round_trips(raw).body else {
            panic!("expected Level3");
        };
        assert_eq!(data[0].asks[0].event, Some(Level3Event::Delete));
        assert!(data[0].bids.is_empty());
    }

    #[test]
    fn decodes_status_announcement() {
        let raw = r#"{"channel":"status","type":"update","data":[{
            "system":"online","api_version":"v2","connection_id":1,"version":"2.0"}]}"#;
        let ChannelData::Status(data) = round_trips(raw).body else {
            panic!("expected Status");
        };
        assert_eq!(data[0].system, SystemStatus::Online);
    }

    /// A periodic status update captured from the public feed on 2026-11-19:
    /// no `connection_id`, and a maintenance window in progress.
    const LIVE_STATUS_UPDATE: &str = r#"{"channel":"status","type":"update","data":[{"version":"2.0.10","system":"online","api_version":"v2","upcoming_maintenance":[{"affected_services":["futures_ws"],"cancel_before_utc":"2026-11-19T10:55:00.000000Z","event_id":70,"expected_end_utc":"2027-03-01T23:59:00.000000Z","expected_start_utc":"2026-11-19T11:00:00.000000Z","order_submission":"blocked","phase":"final_warning_30s","recommended_action":"stop_new_orders","source_url":"https://stspg.io/38zlyxz4s1g6","time_to_start_s":0,"title":"Unified WebSocket API now available for Derivatives"}],"emergency":[]}]}"#;

    #[test]
    fn a_live_status_update_without_connection_id_round_trips() {
        let ChannelData::Status(data) = round_trips(LIVE_STATUS_UPDATE).body else {
            panic!("expected Status");
        };
        assert_eq!(data[0].connection_id, None);
    }

    /// "Update with maintenance status", as Kraken's status docs publish it.
    #[test]
    fn the_docs_maintenance_example_round_trips() {
        let raw = r#"{"channel":"status","data":[{"api_version":"v2","connection_id":13834774380200032777,"system":"online","version":"2.0.0","upcoming_maintenance":[{"event_id":21,"title":"Scheduled Maintenance","expected_start_utc":"2025-08-12T02:00:00Z","expected_end_utc":"2025-08-12T03:00:00Z","time_to_start_s":1800,"phase":"approaching_30m","affected_services":["futures_ws","futures_trading"],"order_submission":"discouraged","recommended_action":"reduce_activity","cancel_before_utc":"2025-08-12T01:55:00Z","source_url":"https://stspg.io/mt18zxvtzz00"}],"emergency":[{"event_id":4821,"title":"Spot Connectivity Incident","incident_status":"identified","impact":"major","affected_services":["futures_ws"],"started_at_utc":"2025-08-12T00:14:30Z","next_steps":[{"applies_to":["futures_ws"],"type":"expected_restart","expected_at_utc":"2025-08-12T00:45:00Z"}],"source_url":"https://status.kraken.com/incidents/4821"}]}],"type":"update"}"#;
        assert!(matches!(round_trips(raw).body, ChannelData::Status(_)));
    }

    /// The docs mark both timestamps nullable: null stays null on the way out.
    #[test]
    fn a_window_without_an_end_or_a_cancel_deadline_round_trips() {
        let raw = LIVE_STATUS_UPDATE
            .replace(r#""2026-11-19T10:55:00.000000Z""#, "null")
            .replace(r#""2027-03-01T23:59:00.000000Z""#, "null");
        assert!(matches!(round_trips(&raw).body, ChannelData::Status(_)));
    }

    #[test]
    fn a_maintenance_field_outside_the_schema_rides_along() {
        let raw =
            LIVE_STATUS_UPDATE.replace(r#""event_id":70,"#, r#""event_id":70,"region":"eu","#);
        assert!(matches!(round_trips(&raw).body, ChannelData::Status(_)));
    }

    /// Nested keys are required, the nullable ones too: drift fails loud.
    #[test]
    fn a_maintenance_entry_without_a_documented_field_fails_the_frame() {
        for field in [
            r#""phase":"final_warning_30s","#,
            r#""expected_end_utc":"2027-03-01T23:59:00.000000Z","#,
        ] {
            let raw = LIVE_STATUS_UPDATE.replace(field, "");
            assert!(ChannelMessage::parse(&raw).is_none(), "{field}");
        }
    }

    #[test]
    fn a_new_maintenance_phase_is_flagged_not_dropped() {
        let raw = LIVE_STATUS_UPDATE.replace("final_warning_30s", "final_warning_10s");
        let msg = ChannelMessage::parse(&raw).expect("an unknown token keeps the frame");
        assert!(msg.body.has_unknown_vocabulary());
    }

    /// Each token on the emergency path, swapped for one Kraken may add later.
    #[test]
    fn a_new_emergency_token_is_flagged_not_dropped() {
        let raw = LIVE_STATUS_UPDATE.replace(
            r#""emergency":[]"#,
            r#""emergency":[{"event_id":1,"title":"t","incident_status":"monitoring","impact":"major","affected_services":["spot_ws"],"started_at_utc":"2026-11-19T10:00:00Z","next_steps":[{"applies_to":["spot_rest"],"type":"expected_online","expected_at_utc":"2026-11-19T11:00:00Z"}],"source_url":""}]"#,
        );
        let known = ChannelMessage::parse(&raw).expect("a documented emergency decodes");
        assert!(!known.body.has_unknown_vocabulary());
        for (token, new) in [
            (r#""monitoring""#, r#""resolved""#),
            (r#""major""#, r#""severe""#),
            (r#""spot_ws""#, r#""options_ws""#),
            (r#""expected_online""#, r#""expected_degraded""#),
            (r#""spot_rest""#, r#""spot_grpc""#),
        ] {
            let msg = ChannelMessage::parse(&raw.replace(token, new))
                .expect("an unknown token keeps the frame");
            assert!(msg.body.has_unknown_vocabulary(), "{new}");
        }
    }

    #[test]
    fn extra_field_on_a_typed_channel_is_not_dropped() {
        // Market payloads tolerate unknown fields on decode but do not carry them
        // (pinned hot-path schemas, no `extra` catch-all — see `ExtraFields`);
        // account/reference payloads preserve them, pinned below.
        let raw = r#"{"channel":"trade","type":"update","data":[{
            "symbol":"BTC/USD","side":"buy","price":50000.1,"qty":0.5,
            "ord_type":"market","trade_id":42,"timestamp":"TS","new_exchange_field":true}]}"#;
        assert!(matches!(
            ChannelMessage::parse(raw),
            Some(ChannelMessage {
                body: ChannelData::Trade(_),
                ..
            })
        ));
    }

    #[test]
    fn unknown_wire_fields_survive_to_the_output_on_account_channels() {
        // The verbatim guarantee main gave these channels, kept under typing: a field
        // Kraken adds decodes into the `extra` catch-all and re-serializes byte-equal
        // (`round_trips` pins that), at the entry level and nested alike — an agent
        // tailing `-o json` never sees a silently narrowed record.
        let raw = r#"{"channel":"executions","type":"update","data":[{
            "order_id":"O1","exec_type":"trade","timestamp":"TS",
            "new_fee_model":{"tier":1},
            "fees":[{"asset":"USD","qty":0.34,"rebate":true}]}],"sequence":3}"#;
        let msg = round_trips(raw);
        let ChannelData::Executions(data) = msg.body else {
            panic!("expected Executions");
        };
        assert_eq!(data[0].extra["new_fee_model"]["tier"], 1);
        assert_eq!(data[0].fees.as_ref().unwrap()[0].extra["rebate"], true);
    }

    #[test]
    fn extra_top_level_field_is_tolerated() {
        let raw = r#"{"channel":"status","type":"update","new_envelope_field":1,"data":[{
            "system":"online","api_version":"v2","connection_id":1,"version":"2.0"}]}"#;
        assert!(ChannelMessage::parse(raw).is_some());
    }

    #[test]
    fn unknown_vocabulary_in_one_entry_keeps_the_whole_frame() {
        let msg = ChannelMessage::parse(
            r#"{"channel":"executions","type":"update","data":[
                {"order_id":"O1","exec_type":"settled","timestamp":"T1"},
                {"order_id":"O2","exec_type":"trade","timestamp":"T2"}]}"#,
        )
        .expect("an unknown enum token degrades one field, never the frame");
        let ChannelData::Executions(entries) = msg.body else {
            panic!("expected Executions");
        };
        assert_eq!(entries[0].exec_type, ExecType::Unknown);
        assert_eq!(
            entries[1].exec_type,
            ExecType::Trade,
            "sibling entries survive typed"
        );
    }

    #[test]
    fn flags_only_frames_carrying_unknown_vocabulary() {
        let drifted = ChannelMessage::parse(
            r#"{"channel":"executions","type":"update","data":[
                {"order_id":"O1","exec_type":"settled","timestamp":"T1"}]}"#,
        )
        .expect("frame decodes");
        assert!(drifted.body.has_unknown_vocabulary());

        let pinned = ChannelMessage::parse(
            r#"{"channel":"executions","type":"update","data":[
                {"order_id":"O1","exec_type":"trade","timestamp":"T1"}]}"#,
        )
        .expect("frame decodes");
        assert!(!pinned.body.has_unknown_vocabulary());
    }

    #[test]
    fn schema_mismatch_on_a_typed_channel_is_a_hard_error() {
        let raw = r#"{"channel":"ticker","type":"update","data":[{"symbol":"BTC/USD",
            "last":"not-a-number"}]}"#;
        assert!(raw.parse::<crate::Inbound>().is_err());
    }

    #[test]
    fn skips_non_data_frames() {
        assert!(ChannelMessage::parse(r#"{"channel":"heartbeat"}"#).is_none());
        assert!(ChannelMessage::parse(r#"{"method":"subscribe","success":true}"#).is_none());
    }

    /// [`Channel`] and [`ChannelData`]'s tag strings are two vocabularies
    /// synced only by name: a channel without a payload counterpart would
    /// compile and first fail on a live frame. Pin the pairing here
    /// instead.
    #[test]
    fn every_channel_in_the_catalogue_dispatches_to_a_payload() {
        use strum::IntoEnumIterator;
        let subscribables = SubscribableChannel::iter().map(|sub| {
            let data = match sub {
                SubscribableChannel::Instrument => r#"{"assets":[],"pairs":[]}"#,
                _ => "[]",
            };
            (sub.to_string(), data)
        });
        // `status` carries data but is not subscribable; `heartbeat` is payload-less
        // and routed before decode.
        for (channel, data) in subscribables.chain([("status".into(), "[]")]) {
            let raw = format!(r#"{{"channel":"{channel}","type":"update","data":{data}}}"#);
            assert!(
                ChannelMessage::parse(&raw).is_some(),
                "channel `{channel}` has no ChannelData counterpart"
            );
        }
    }
}
