//! Deterministic paper execution against a recorded tape.
//!
//! The journal lock serializes lazy fills, while the pump writes a separate
//! session tape. A cursor only prevents replaying already-decided frames.

use crate::{ReplayError, Result, mark::Table as MarkTable, resolve_source_path};
use chrono::{DateTime, Utc};
use kraken_core::{Channel, ChannelData, ChannelMessage};
use kraken_paper::{
    Quote,
    spot::{PaperState, Quotes, SpotQuotes, Valuation, account::PaperAccount},
};
use kraken_recording::{MarketEvent, Source, TapeRef, TapeSource, write_json_atomic};
use kraken_session::manifest::SessionSource;
use kraken_types::{AssetCode, Symbol, VenuePair};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// The venue cursor's file name inside a session directory.
const VENUE_CURSOR_FILE: &str = "venue_cursor.json";

/// A replay session's offline quotes: the affine map, the source tape, and
/// the mark table the fold warms. Live runs never construct one.
pub struct ReplayQuotes {
    source: SessionSource,
    source_path: PathBuf,
    cursor_path: PathBuf,
    /// Behind a lock so the port reads through `&self`; every fold is
    /// synchronous, so no guard lives across an await.
    table: Mutex<MarkTable>,
    /// Wall-clock instant the fold must not advance past — a closed
    /// window's recorded end. `None` while the session is live: fold to now.
    ceiling: Option<DateTime<Utc>>,
}

/// Last folded tape position, in source-tape coordinates. Ordering matches
/// the reader's `(at, seq)` yield order.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Cursor {
    at: DateTime<Utc>,
    seq: i64,
}

impl ReplayQuotes {
    /// The venue for a session whose source block is already in hand
    /// (run stop/show, which have loaded session.json anyway). The cursor lives
    /// in the session's own directory — one cursor per window, never shared.
    pub fn for_run(
        library: &Path,
        scope: &Path,
        session_dir: &Path,
        source: SessionSource,
        ceiling: Option<DateTime<Utc>>,
    ) -> Result<Self> {
        let tape: TapeRef = source.tape.parse()?;
        let source_path = resolve_source_path(library, scope, &tape)?;
        Ok(Self {
            source,
            source_path,
            cursor_path: session_dir.join(VENUE_CURSOR_FILE),
            table: Mutex::default(),
            ceiling,
        })
    }

    /// Fold the source tape up to the current session instant: every due
    /// frame warms the marks; frames past the cursor also decide resting
    /// fills, journaled at their session-time instants (tape-time
    /// attribution stays derivable through the affine map).
    pub fn fold_due(&self, account: &mut PaperAccount) -> Result<()> {
        let due = self.due();
        let cursor: Option<Cursor> = read_cursor(&self.cursor_path)?;
        let reader = TapeSource::open(&self.source_path)?;
        let mut marks = self.marks();
        let mut last = cursor;
        for event in reader.read()? {
            if event.at > due {
                break;
            }
            let moved = marks.observe(&event.frame);
            let past_cursor = cursor.is_none_or(|c| (event.at, event.seq) > (c.at, c.seq));
            if past_cursor {
                if moved {
                    settle_fills(&marks, account, self.source.session_time(event.at))?;
                }
                last = Some(Cursor {
                    at: event.at,
                    seq: event.seq,
                });
            }
        }
        // An order placed after the last mark move can already cross the
        // standing marks — the live venue would fill it on the next
        // reconcile, so the fold settles once more at the due instant.
        settle_fills(&marks, account, self.source.session_time(due))?;
        if last != cursor {
            write_json_atomic(&self.cursor_path, &last)?;
        }
        Ok(())
    }

    /// Warm the marks to the current session instant, deciding no fill and
    /// moving no cursor: a dry run prices off the tape without changing it.
    /// The table is rebuilt, so a repeat never observes a frame twice.
    pub fn observe_due(&self) -> Result<()> {
        let due = self.due();
        let mut table = MarkTable::default();
        for event in TapeSource::open(&self.source_path)?.read()? {
            if event.at > due {
                break;
            }
            table.observe(&event.frame);
        }
        *self.marks() = table;
        Ok(())
    }

    /// The tape instant the session has reached: its recorded end once closed.
    fn due(&self) -> DateTime<Utc> {
        self.source.tape_time(self.ceiling.unwrap_or_else(Utc::now))
    }

    /// Poisoning needs a panic mid-observe, which this crate's lints rule out;
    /// were one to happen, the next fold re-observes the tape from its start.
    fn marks(&self) -> MutexGuard<'_, MarkTable> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The pair's current tape mark, mid both sides: the top-of-book proxy
    /// the scorecard's replay caveats disclose.
    pub fn mark_quote(&self, symbol: &Symbol) -> Result<Quote> {
        self.marks()
            .quote(symbol)
            .ok_or_else(|| ReplayError::NoMark {
                symbol: symbol.clone(),
                tape: self.source.tape.clone(),
            })
    }

    /// Value the account from the folded marks — never REST: a live price
    /// against a recorded tape would be a lie.
    pub fn valuation(&self, state: &PaperState) -> Valuation {
        state.valuation(
            &self
                .marks()
                .quotes_in(&AssetCode::from_wire(state.starting_currency())),
        )
    }
}

/// The tape is the venue: a quote is the folded mark, a settle is the strict
/// fold (an unusable source tape is no command's to hide), and the value is
/// marked off the tape, never REST.
impl SpotQuotes for ReplayQuotes {
    type Error = ReplayError;

    async fn quote(&self, pair: &VenuePair) -> Result<Quote> {
        self.mark_quote(pair.symbol())
    }

    async fn settle(&self, account: &mut PaperAccount) -> Result<()> {
        self.fold_due(account)
    }

    async fn catch_up(&self) -> Result<()> {
        self.observe_due()
    }

    async fn value(&self, state: &PaperState) -> Valuation {
        self.valuation(state)
    }
}

/// Value a replay's opening from the frames at the tape instant it starts on,
/// plus the subscribe snapshots: Kraken sends one per channel and symbol at
/// subscribe, each the state at the start, so a multi-symbol tape opens priced.
/// A later update is a price the session has not reached, and so is a
/// reconnect's forced snapshot: one for a channel and symbol the tape already
/// carried, or any snapshot on a channel that opened with updates. The opening
/// stops there, and a holding first marked by either stays unmarked.
pub fn opening_valuation(
    frames: &[MarketEvent],
    start: DateTime<Utc>,
    state: &PaperState,
) -> Valuation {
    let mut marks = MarkTable::default();
    let mut seen = HashSet::new();
    // A channel whose first frame is an update was subscribed without
    // snapshots, so any later snapshot on it is a reconnect's.
    let mut opened = HashSet::new();
    let mut without_snapshot = HashSet::new();
    for event in frames {
        let keys = frame_keys(&event.frame);
        let channel = event.frame.channel();
        let first_on_channel = !keys.is_empty() && opened.insert(channel);
        if event.frame.is_snapshot() {
            if without_snapshot.contains(&channel) || !keys.into_iter().all(|key| seen.insert(key))
            {
                break;
            }
            marks.observe(&event.frame);
        } else {
            if first_on_channel {
                without_snapshot.insert(channel);
            }
            seen.extend(keys);
            if event.at <= start {
                marks.observe(&event.frame);
            }
        }
    }
    state.valuation(&marks.quotes_in(&AssetCode::from_wire(state.starting_currency())))
}

/// The `(channel, symbol)` pairs a frame covers.
fn frame_keys(frame: &ChannelMessage) -> HashSet<(Channel, String)> {
    let symbols: Vec<&String> = match &frame.body {
        ChannelData::Ticker(entries) => entries.iter().map(|entry| &entry.symbol).collect(),
        ChannelData::Trade(entries) => entries.iter().map(|entry| &entry.symbol).collect(),
        ChannelData::Ohlc(entries) => entries.iter().map(|entry| &entry.symbol).collect(),
        ChannelData::Book(entries) => entries.iter().map(|entry| &entry.symbol).collect(),
        _ => Vec::new(),
    };
    symbols
        .into_iter()
        .map(|symbol| (frame.channel(), symbol.clone()))
        .collect()
}

/// Journal the fills `marks` trigger, stamped `at`. Most frames rest no
/// orders (market-order and DCA strategies), so the price map is built only
/// for the orders that exist.
fn settle_fills(marks: &MarkTable, account: &mut PaperAccount, at: DateTime<Utc>) -> Result<()> {
    let quotes: Quotes = account
        .resting_orders()
        .iter()
        .filter_map(|order| {
            let symbol = order.symbol().ok()?;
            let quote = marks.quote(&symbol)?;
            Some((symbol, quote))
        })
        .collect();
    if !quotes.is_empty() {
        account.settle(&quotes, at)?;
    }
    Ok(())
}

fn read_cursor(path: &Path) -> Result<Option<Cursor>> {
    match std::fs::read_to_string(path) {
        Ok(data) => Ok(serde_json::from_str(&data).map_err(ReplayError::DamagedCursor)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ReplayError::CursorIo(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use kraken_paper::{
        OrderSide,
        spot::{AccountEvent, PaperConfig, account::Origin},
    };
    use rust_decimal_macros::dec;

    fn ticker_line(symbol: &str, ts: &str, ask: f64, bid: f64) -> String {
        serde_json::json!({
            "channel": "ticker", "type": "update",
            "data": [{
                "symbol": symbol, "bid": bid, "bid_qty": 1.0, "ask": ask, "ask_qty": 1.0,
                "last": bid, "volume": 100.0, "vwap": bid, "low": bid, "high": ask,
                "change": 0.0, "change_pct": 0.0, "timestamp": ts
            }]
        })
        .to_string()
    }

    /// A finalized three-frame BTC/USD tape: 50k → 48k → 52k.
    fn write_tape(base: &Path) {
        write_tape_of(base, "BTC/USD");
    }

    fn write_tape_of(base: &Path, symbol: &str) {
        let dir = kraken_recording::tapes_root(base);
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            ticker_line(symbol, "2026-01-01T00:00:00Z", 50_000.0, 50_000.0),
            ticker_line(symbol, "2026-01-01T00:00:10Z", 48_000.0, 48_000.0),
            ticker_line(symbol, "2026-01-01T00:00:20Z", 52_000.0, 52_000.0),
        ]
        .join("\n");
        std::fs::write(dir.join("tape.jsonl"), lines + "\n").unwrap();
        std::fs::write(
            dir.join("tape.jsonl.meta.json"),
            serde_json::json!({
                "schema_version": kraken_recording::schema::SCHEMA_VERSION,
                "source": "kraken-spot-ws-v2",
                "symbols": [symbol],
                "channels": ["ticker"],
                "window_start": "2026-01-01T00:00:00Z",
                "cli_version": "0.0.0-test",
                "window_end": "2026-01-01T00:00:20Z",
                "events_dropped": 0,
                "frames_unparsed": 0,
                "reconnect_count": 0
            })
            .to_string(),
        )
        .unwrap();
    }

    /// A session whose whole tape is already due: `started_at` sits an hour
    /// in the past, so `tape_time(now)` is far beyond the last frame.
    fn source() -> SessionSource {
        SessionSource {
            tape: "tape:tape".to_string(),
            speed: 1.0,
            anchor: "2026-01-01T00:00:00Z".parse().unwrap(),
            started_at: Utc::now() - Duration::hours(1),
            content_hash: None,
        }
    }

    fn venue(base: &Path, source: SessionSource, ceiling: Option<DateTime<Utc>>) -> ReplayQuotes {
        let session_dir = kraken_session::session::session_dir(base, 1);
        std::fs::create_dir_all(&session_dir).unwrap();
        ReplayQuotes::for_run(base, base, &session_dir, source, ceiling).unwrap()
    }

    fn funded(base: &Path) -> PaperAccount {
        let mut account = PaperAccount::open_at(base.join("journal.jsonl"), Origin::Cli).unwrap();
        account
            .fund(PaperConfig {
                balance: dec!(10_000),
                currency: "USD".to_string(),
                fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                slippage_rate: kraken_paper::Rate::try_from(dec!(0)).unwrap(),
            })
            .unwrap();
        account
    }

    fn venue_and_account(base: &Path) -> (ReplayQuotes, PaperAccount) {
        (venue(base, source(), None), funded(base))
    }

    fn rest_buy(account: &mut PaperAccount, pair: &str) {
        let order = account
            .state()
            .unwrap()
            .decide_limit_order(
                OrderSide::Buy,
                &pair.parse().unwrap(),
                dec!(0.1),
                dec!(49_000),
                chrono::Utc::now(),
            )
            .unwrap();
        let records = account.stamp(vec![AccountEvent::OrderSubmitted { order }]);
        account.append(&records).unwrap();
    }

    #[test]
    fn fold_settles_a_crossing_limit_order_at_tape_time_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape(base);
        let (venue, mut account) = venue_and_account(base);

        // Resting buy at 49k: the 48k frame crosses it; the 52k one must not
        // refill it.
        rest_buy(&mut account, "BTC/USD");

        venue.fold_due(&mut account).unwrap();
        let state = account.state().unwrap();
        assert_eq!(
            state.filled_trades().len(),
            1,
            "one fill from the 48k frame"
        );
        let fill = &state.filled_trades()[0];
        assert_eq!(fill.volume, dec!(0.1));
        // The fill lands at the frame's session-time instant, not the fold's
        // wall clock: 10 tape seconds after started_at.
        let expected = venue
            .source
            .session_time("2026-01-01T00:00:10Z".parse().unwrap());
        assert_eq!(fill.filled_at, expected);
    }

    /// Regression: a resting order kept its `XBTUSD` spelling while the marks
    /// were keyed `BTCUSD`, so it never filled on replay.
    #[test]
    fn a_resting_order_fills_whatever_its_pair_is_spelled() {
        for pair in ["XBTUSD", "XXBTZUSD", "xbt/usd"] {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path();
            write_tape(base);
            let (venue, mut account) = venue_and_account(base);
            rest_buy(&mut account, pair);

            venue.fold_due(&mut account).unwrap();
            assert_eq!(account.state().unwrap().filled_trades().len(), 1, "{pair}");
        }
    }

    /// Regression: replay priced fills with valuation's marks, which hold
    /// only pairs quoted in the account currency, so an XRP/RLUSD order in a
    /// USD account never filled.
    #[test]
    fn a_resting_order_quoted_outside_the_account_currency_fills() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape_of(base, "XRP/RLUSD");
        let (venue, mut account) = venue_and_account(base);
        let rlusd = account
            .state()
            .unwrap()
            .decide_market_order(
                OrderSide::Buy,
                &"RLUSD/USD".parse().unwrap(),
                dec!(5_000),
                kraken_paper::Quote {
                    ask: dec!(1),
                    bid: dec!(1),
                },
                chrono::Utc::now(),
            )
            .unwrap();
        let records = account.stamp(vec![AccountEvent::OrderFilled { trade: rlusd }]);
        account.append(&records).unwrap();
        rest_buy(&mut account, "XRP/RLUSD");

        venue.fold_due(&mut account).unwrap();
        let fills = &account.state().unwrap().filled_trades();
        assert_eq!(
            fills.last().unwrap().pair,
            "XRPRLUSD",
            "the XRP/RLUSD buy filled"
        );
    }

    /// Regression: a market order's slashless `XRPRLUSD` read again as
    /// XRPRL/USD, so the tape's XRP/RLUSD mark was never found.
    #[test]
    fn a_market_price_comes_from_the_symbol_not_the_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape_of(base, "XRP/RLUSD");
        let (venue, mut account) = venue_and_account(base);
        venue.fold_due(&mut account).unwrap();

        let pair: kraken_types::VenuePair = "XRP/RLUSD".parse().unwrap();
        let quote = venue.mark_quote(pair.symbol()).unwrap();
        assert_eq!((quote.ask, quote.bid), (dec!(50_000), dec!(50_000)));
    }

    #[test]
    fn refolding_never_duplicates_fills() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape(base);
        let (venue, mut account) = venue_and_account(base);
        rest_buy(&mut account, "BTC/USD");
        venue.fold_due(&mut account).unwrap();
        assert_eq!(account.state().unwrap().filled_trades().len(), 1);

        // Fresh venue (as a new command process would build): the cursor
        // keeps folded frames folded. `self::`: the local `venue` shadows it.
        let venue = self::venue(base, source(), None);
        venue.fold_due(&mut account).unwrap();
        assert_eq!(
            account.state().unwrap().filled_trades().len(),
            1,
            "cursor prevents re-deciding folded frames"
        );
    }

    #[test]
    fn a_finalized_session_does_not_fold_past_its_recorded_end() {
        // The bug: after stop, a paper command re-folds up to tape_time(now)
        // and journals a fill from a frame the session never reached. The ceiling
        // (the session's recorded end) must cap the fold so the sealed journal
        // stays reproducible.
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape(base);
        let source = source();
        // Cap 5 tape-seconds in — before the t+10s (48k) frame that crosses.
        let ceiling = Some(source.started_at + Duration::seconds(5));
        let venue = venue(base, source, ceiling);
        let mut account = funded(base);
        rest_buy(&mut account, "BTC/USD");

        venue.fold_due(&mut account).unwrap();

        assert!(
            account.state().unwrap().filled_trades().is_empty(),
            "the 48k frame is past the ceiling, so the resting buy must not fill"
        );
    }

    /// A dry run's warm-up: marks at the due frame, no cursor written, and a
    /// second warm-up does not count the frames twice.
    #[test]
    fn observing_warms_the_marks_without_moving_the_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape(base);
        let source = source();
        // Two frames due (50k, 48k): their mean is 49k; seen twice, the
        // three-frame median would read 48k.
        let ceiling = Some(source.started_at + Duration::seconds(15));
        let venue = venue(base, source, ceiling);

        venue.observe_due().unwrap();
        venue.observe_due().unwrap();

        let btc = Symbol::new("BTC/USD").unwrap();
        assert_eq!(venue.mark_quote(&btc).unwrap().ask, dec!(49_000));
        assert!(!venue.cursor_path.exists(), "a dry run moved the cursor");
    }

    #[test]
    fn a_mark_quote_is_the_folded_mark_and_absent_marks_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape(base);
        let (venue, mut account) = venue_and_account(base);

        let btc = Symbol::new("BTC/USD").unwrap();
        assert!(venue.mark_quote(&btc).is_err(), "no fold yet, no mark");
        venue.fold_due(&mut account).unwrap();
        let Quote { ask, bid } = venue.mark_quote(&btc).unwrap();
        // Mid both sides — the top-of-book proxy. The mark rides the same
        // 3-observation median guard as the scoring fold: median(50k, 48k,
        // 52k) = 50k, so pricing and scoring can never disagree on a mark.
        assert_eq!((ask, bid), (dec!(50_000), dec!(50_000)));
        assert!(venue.mark_quote(&Symbol::new("ETH/USD").unwrap()).is_err());
    }

    #[test]
    fn value_marks_holdings_from_the_tape_never_rest() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        write_tape(base);
        let (venue, mut account) = venue_and_account(base);
        rest_buy(&mut account, "BTC/USD");
        venue.fold_due(&mut account).unwrap();

        let valuation = venue.valuation(account.state().unwrap());
        let (value, complete) = (valuation.value, valuation.is_complete());
        // The fill costs 0.1 × 49k (the two-observation warm-up mean when the
        // 48k frame crossed); the end mark is the 3-frame median 50k:
        // 10_000 − 4_900 + 0.1 × 50_000 = 10_100.
        assert_eq!(value, dec!(10_100));
        assert!(complete);
    }

    /// Regression: the opening once took a holding's first mark from anywhere
    /// on the tape, a price the session had not reached when it started.
    #[test]
    fn the_opening_leaves_a_holding_first_marked_after_the_start_unpriced() {
        let frames = [
            trade_frame("update", "2026-01-01T00:00:00Z", "ETH/USD", 3_000.0),
            trade_frame("update", "2026-01-01T01:00:00Z", "BTC/USD", 90.0),
        ];
        let dir = tempfile::tempdir().unwrap();
        let account = holding_btc_and_eth(dir.path());

        let opening = opening_valuation(&frames, frames[0].at, account.state().unwrap());
        assert_eq!(
            opening.value,
            dec!(12_998),
            "cash + ETH at 3_000; BTC is not priced"
        );
        assert!(opening.unmarked.contains("BTC"), "{:?}", opening.unmarked);
    }

    /// Bob !173: a tape's symbols subscribe a moment apart, so only the first
    /// one's frame sits at the start instant.
    #[test]
    fn the_opening_prices_every_symbol_of_the_subscribe_snapshots() {
        let frames = [
            trade_frame("snapshot", "2026-01-01T00:00:00Z", "ETH/USD", 3_000.0),
            trade_frame("snapshot", "2026-01-01T00:00:00.400Z", "BTC/USD", 90.0),
            trade_frame("update", "2026-01-01T00:00:01Z", "BTC/USD", 95.0),
        ];
        let dir = tempfile::tempdir().unwrap();
        let account = holding_btc_and_eth(dir.path());

        let opening = opening_valuation(&frames, frames[0].at, account.state().unwrap());
        assert!(opening.is_complete(), "{:?}", opening.unmarked);
        assert_eq!(
            opening.value,
            dec!(13_088),
            "cash + ETH at 3_000 + BTC at 90"
        );
    }

    /// A reconnect re-sends every snapshot at a later price: the opening must
    /// stop at the first repeat, not take that price.
    #[test]
    fn the_opening_stops_at_a_reconnect_snapshot() {
        let frames = [
            trade_frame("snapshot", "2026-01-01T00:00:00Z", "ETH/USD", 3_000.0),
            trade_frame("snapshot", "2026-01-01T01:00:00Z", "ETH/USD", 3_500.0),
            trade_frame("snapshot", "2026-01-01T01:00:00.400Z", "BTC/USD", 90.0),
        ];
        let dir = tempfile::tempdir().unwrap();
        let account = holding_btc_and_eth(dir.path());

        let opening = opening_valuation(&frames, frames[0].at, account.state().unwrap());
        assert_eq!(
            opening.value,
            dec!(12_998),
            "ETH at 3_000; BTC is not priced"
        );
        assert!(opening.unmarked.contains("BTC"), "{:?}", opening.unmarked);
    }

    /// Bob !173: a trade tape starts with updates (Kraken sends no trade
    /// snapshot by default), so a reconnect's forced snapshots are the first
    /// ones, at the later price.
    #[test]
    fn the_opening_ignores_a_reconnect_snapshot_on_a_tape_that_starts_with_updates() {
        let frames = [
            trade_frame("update", "2026-01-01T00:00:00Z", "BTC/USD", 90.0),
            trade_frame("update", "2026-01-01T00:10:00Z", "ETH/USD", 3_000.0),
            trade_frame("snapshot", "2026-01-01T01:00:00Z", "BTC/USD", 120.0),
            trade_frame("snapshot", "2026-01-01T01:00:00.400Z", "ETH/USD", 3_500.0),
        ];
        let dir = tempfile::tempdir().unwrap();
        let account = holding_btc_and_eth(dir.path());

        let opening = opening_valuation(&frames, frames[0].at, account.state().unwrap());
        assert_eq!(
            opening.value,
            dec!(10_088),
            "cash + BTC at 90; ETH is not priced"
        );
        assert!(opening.unmarked.contains("ETH"), "{:?}", opening.unmarked);
    }

    /// Bob !173: a symbol with no frame before the reconnect gets its first
    /// one from the reconnect's snapshot, at the later price.
    #[test]
    fn the_opening_ignores_a_first_snapshot_on_a_channel_that_opened_with_updates() {
        let frames = [
            trade_frame("update", "2026-01-01T00:00:00Z", "ETH/USD", 3_000.0),
            trade_frame("snapshot", "2026-01-01T01:00:00Z", "BTC/USD", 120.0),
            trade_frame("snapshot", "2026-01-01T01:00:00.400Z", "ETH/USD", 3_500.0),
        ];
        let dir = tempfile::tempdir().unwrap();
        let account = holding_btc_and_eth(dir.path());

        let opening = opening_valuation(&frames, frames[0].at, account.state().unwrap());
        assert_eq!(
            opening.value,
            dec!(12_998),
            "cash + ETH at 3_000; BTC is not priced"
        );
        assert!(opening.unmarked.contains("BTC"), "{:?}", opening.unmarked);
    }

    fn trade_frame(kind: &str, ts: &str, symbol: &str, price: f64) -> MarketEvent {
        MarketEvent {
            at: ts.parse().unwrap(),
            seq: 0,
            frame: kraken_core::ChannelMessage::parse(
                &serde_json::json!({
                    "channel": "trade", "type": kind,
                    "data": [{
                        "symbol": symbol, "side": "buy", "price": price, "qty": 1.0,
                        "ord_type": "market", "trade_id": 1, "timestamp": ts
                    }]
                })
                .to_string(),
            )
            .unwrap(),
        }
    }

    /// A funded account that bought 1 BTC and 1 ETH at 1 each.
    fn holding_btc_and_eth(dir: &Path) -> PaperAccount {
        let mut account = funded(dir);
        for pair in ["BTC/USD", "ETH/USD"] {
            let one = Quote {
                ask: dec!(1),
                bid: dec!(1),
            };
            let trade = account
                .state()
                .unwrap()
                .decide_market_order(
                    OrderSide::Buy,
                    &pair.parse().unwrap(),
                    dec!(1),
                    one,
                    Utc::now(),
                )
                .unwrap();
            let records = account.stamp(vec![AccountEvent::OrderFilled { trade }]);
            account.append(&records).unwrap();
        }
        account
    }
}
