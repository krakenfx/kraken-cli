//! Run policy over a scope — the directory holding a `journal.jsonl`, be it
//! a workspace or the config root for the real account. The artifact itself
//! (layout, `session.json`, the windowed reader) lives in
//! `kraken_session::run`; here is what the artifact cannot know: how ordinals
//! allocate, what a session ref resolves to, which run is active, and the
//! reconciliation that heals a live journal from venue history.

use crate::{Result, WorkspaceError, ledger::Heal};
use chrono::{DateTime, Utc};
use kraken_core::OrderSide;
use kraken_paper::{
    FillId, OrderId,
    spot::{
        AccountEvent, BALANCE_DUST, PaperOrder, PaperTrade, VenueSnapshot, account::PaperAccount,
    },
};
use kraken_session::{
    manifest::SessionManifest,
    session::{parse_ordinal, session_dir, session_file_path, sessions_root},
};
use kraken_types::{SymbolError, VenuePair};
use rust_decimal::Decimal;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    path::Path,
    str::FromStr,
};

/// A session's identity within its scope. Displays — and serializes — as the
/// directory name `s<n>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionId(u32);

impl SessionId {
    pub fn ordinal(self) -> u32 {
        self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.0)
    }
}

impl Serialize for SessionId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

/// How a `--session` argument addresses a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRefSpec {
    /// The highest ordinal on disk — the default everywhere.
    Latest,
    Ordinal(u32),
    Label(String),
}

impl FromStr for SessionRefSpec {
    type Err = std::convert::Infallible;

    /// Never fails: `latest` and `s<n>` have fixed meanings, anything else
    /// is a label lookup (which fails later, with the sessions listed).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "latest" => Self::Latest,
            other => match parse_ordinal(other) {
                Some(n) => Self::Ordinal(n),
                None => Self::Label(other.to_string()),
            },
        })
    }
}

impl fmt::Display for SessionRefSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Latest => write!(f, "latest"),
            Self::Ordinal(n) => write!(f, "s{n}"),
            Self::Label(label) => write!(f, "{label}"),
        }
    }
}

/// Liveness derived at read time, never stored: `session.json` says whether the
/// window closed; the recording lock says whether a recorder still writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SessionStatus {
    /// Window open, recorder lock held.
    Recording,
    /// Window closed by `session stop`.
    Stopped,
    /// Window open but no recorder holds the tape — a crash or kill. Never
    /// blocks the next `session start`.
    Aborted,
    /// An unreadable `session.json`; described, never dropped from the listing.
    Damaged,
}

/// One `run list` row.
#[derive(Debug, Clone, Serialize)]
pub struct SessionRecord {
    pub session: SessionId,
    pub status: SessionStatus,
    pub label: Option<String>,
    pub experiment: Option<String>,
    /// The replay source ref, when the session replayed a tape.
    pub source: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    /// What is wrong, for a damaged row.
    pub note: Option<String>,
}

/// Allocate the next session: `max(s<n>) + 1`, never reusing an ordinal (no
/// command deletes a session directory). Refuses while a session is still
/// recording, and refuses a label another run already carries.
///
/// Caller contract: hold the scope journal's writer lock (the open
/// `PaperAccount`) across allocate → provision → start-marker append. That
/// lock is what serializes two concurrent `session start`s — this function only
/// scans.
pub fn allocate(scope: &Path, label: Option<&str>) -> Result<SessionId> {
    if let Some((active, _)) = active(scope)? {
        return Err(WorkspaceError::SessionActive {
            session: active.to_string(),
        });
    }
    let runs = list(scope)?;
    if let Some(label) = label
        && let Some(taken) = runs.iter().find(|r| r.label.as_deref() == Some(label))
    {
        return Err(WorkspaceError::LabelTaken {
            label: label.to_string(),
            session: taken.session.to_string(),
        });
    }
    let next = runs.iter().map(|r| r.session.0).max().unwrap_or(0) + 1;
    Ok(SessionId(next))
}

/// Every run in the scope, ordinal-sorted (numerically — `r10` after `r2`).
/// A damaged `session.json` becomes a described row, never a failed listing.
pub fn list(scope: &Path) -> Result<Vec<SessionRecord>> {
    let entries = match std::fs::read_dir(sessions_root(scope)) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut runs = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(ordinal) = entry.file_name().to_str().and_then(parse_ordinal) else {
            continue;
        };
        runs.push(record(scope, SessionId(ordinal)));
    }
    runs.sort_by_key(|r| r.session.0);
    Ok(runs)
}

fn record(scope: &Path, run: SessionId) -> SessionRecord {
    match SessionManifest::load(&session_file_path(scope, run.0)) {
        Ok(manifest) => SessionRecord {
            session: run,
            status: status_of(scope, run, &manifest),
            label: manifest.label.clone(),
            experiment: manifest.experiment.clone(),
            source: manifest.source.as_ref().map(|s| s.tape.clone()),
            started_at: Some(manifest.window.started_at),
            ended_at: manifest.window.ended_at,
            note: None,
        },
        Err(err) => SessionRecord {
            session: run,
            status: SessionStatus::Damaged,
            label: None,
            experiment: None,
            source: None,
            started_at: None,
            ended_at: None,
            note: Some(err.to_string()),
        },
    }
}

/// Resolve a session ref to its contract. `Latest` with no runs, an unknown
/// ordinal, or an unknown label all name what WAS addressable.
pub fn resolve(scope: &Path, spec: &SessionRefSpec) -> Result<(SessionId, SessionManifest)> {
    let load = |run: SessionId| -> Result<(SessionId, SessionManifest)> {
        Ok((
            run,
            SessionManifest::load(&session_file_path(scope, run.0))?,
        ))
    };
    match spec {
        SessionRefSpec::Ordinal(n) => {
            if !session_file_path(scope, *n).exists() {
                return Err(not_found(scope, spec));
            }
            load(SessionId(*n))
        }
        SessionRefSpec::Latest => {
            let latest = list(scope)?.into_iter().map(|r| r.session).max();
            match latest {
                Some(run) => load(run),
                None => Err(not_found(scope, spec)),
            }
        }
        SessionRefSpec::Label(label) => {
            let runs = list(scope)?;
            let hit = runs
                .iter()
                .find(|r| r.label.as_deref() == Some(label.as_str()));
            match hit {
                Some(row) => load(row.session),
                None => Err(not_found(scope, spec)),
            }
        }
    }
}

fn not_found(scope: &Path, spec: &SessionRefSpec) -> WorkspaceError {
    let known = list(scope)
        .map(|runs| {
            runs.iter()
                .map(|r| match &r.label {
                    Some(label) => format!("{} ({label})", r.session),
                    None => r.session.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    WorkspaceError::SessionNotFound {
        reference: spec.to_string(),
        known: if known.is_empty() {
            "none yet — start one with 'kraken session start'".to_string()
        } else {
            known
        },
    }
}

/// The run still recording in this scope, if any: window open AND a recorder
/// holding one of the session's tape locks. Aborted runs (open window, dead
/// recorder) never count — a crash must not block the next start.
pub fn active(scope: &Path) -> Result<Option<(SessionId, SessionManifest)>> {
    for row in list(scope)?.into_iter().rev() {
        if row.status != SessionStatus::Recording {
            continue;
        }
        let manifest = SessionManifest::load(&session_file_path(scope, row.session.0))?;
        return Ok(Some((row.session, manifest)));
    }
    Ok(None)
}

fn status_of(scope: &Path, run: SessionId, manifest: &SessionManifest) -> SessionStatus {
    if manifest.window.ended_at.is_some() {
        return SessionStatus::Stopped;
    }
    let dir = session_dir(scope, run.0);
    let alive = manifest
        .recordings
        .iter()
        .any(|rec| kraken_recording::is_lock_held(&dir.join(&rec.file)));
    if alive {
        SessionStatus::Recording
    } else {
        SessionStatus::Aborted
    }
}

/// True when a window anchored at or before `live_since` held simulated
/// fills. Anchor on its end, or its start if never sealed: promotion refuses
/// only recording sessions, so an unsealed earlier window is a paper run.
pub fn predates_live(
    window_anchor: Option<DateTime<Utc>>,
    live_since: Option<DateTime<Utc>>,
) -> bool {
    match (window_anchor, live_since) {
        (Some(anchor), Some(live)) => anchor <= live,
        _ => false,
    }
}

/// One venue trade as `session stop` reconciliation consumes it — parsed by the
/// binary from `TradesHistory`, joined here by txid.
#[derive(Debug, Clone)]
pub struct VenueFill {
    /// The venue trade txid — becomes `PaperTrade.id`, the idempotency key.
    pub txid: String,
    /// The venue order txid — becomes `PaperTrade.order_id`, the same key
    /// the live mirror stamps at submission.
    pub order_txid: String,
    pub pair: String,
    pub side: OrderSide,
    pub volume: Decimal,
    pub price: Decimal,
    pub fee: Decimal,
    pub cost: Decimal,
    pub time: DateTime<Utc>,
}

/// The instants a session window covers, both ends included: its start and
/// stop markers are stamped at them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillWindow {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

impl FillWindow {
    pub fn contains(&self, at: DateTime<Utc>) -> bool {
        self.from <= at && at <= self.to
    }
}

/// The venue fills inside `window` the journal has not seen, keyed on venue
/// txid == `PaperTrade.id` so a second `session stop` appends nothing. Kraken
/// bounds its history in whole seconds, so `venue` may hold fills outside it.
pub fn missing_fills<'v>(
    known: &[PaperTrade],
    venue: &'v [VenueFill],
    window: FillWindow,
) -> Vec<&'v VenueFill> {
    let seen: HashSet<&str> = known.iter().map(|t| t.id.as_str()).collect();
    venue
        .iter()
        .filter(|fill| window.contains(fill.time) && !seen.contains(fill.txid.as_str()))
        .collect()
}

/// Append the venue fills inside `window` the journal has not seen, at their
/// venue instants, then adopt the venue's balances as one `Reconciled`
/// snapshot at the window's end. One durable batch.
pub fn heal_window(
    account: &mut PaperAccount,
    fills: &[VenueFill],
    snapshot: VenueSnapshot,
    window: FillWindow,
) -> Result<()> {
    let known = account.state()?.filled_trades();
    let mut records = Vec::new();
    for fill in missing_fills(known, fills, window) {
        let trade = match PaperTrade::try_from(fill) {
            Ok(trade) => trade,
            Err(err) => {
                tracing::warn!(txid = %fill.txid, pair = %fill.pair, %err, "venue fill not mappable; left visible in drift");
                continue;
            }
        };
        records.extend(account.stamp_at(vec![AccountEvent::OrderFilled { trade }], fill.time));
    }
    // `Reconciled` adopts the balances wholesale, so an incomplete snapshot
    // would durably close the window at near-zero equity. Recovered fills stay
    // (additive, idempotent); the balance truth waits for a reachable venue.
    if snapshot.complete {
        records.extend(account.stamp_at(vec![AccountEvent::Reconciled(snapshot)], window.to));
    }
    Ok(account.append(&records)?)
}

/// A venue fill in the journal's trade shape, joined by txid like the mirror's
/// submissions: `id` = venue trade txid, `order_id` = order txid.
impl TryFrom<&VenueFill> for PaperTrade {
    type Error = SymbolError;

    fn try_from(fill: &VenueFill) -> std::result::Result<Self, SymbolError> {
        let pair: VenuePair = fill.pair.parse()?;
        let symbol = pair.symbol();
        Ok(Self {
            id: FillId::from(fill.txid.as_str()),
            order_id: OrderId::from(fill.order_txid.as_str()),
            pair: pair.venue().to_owned(),
            base: symbol.base().to_owned(),
            quote: symbol.quote().to_owned(),
            side: fill.side,
            volume: fill.volume,
            price: fill.price,
            fee: fill.fee,
            cost: fill.cost,
            filled_at: fill.time,
            reference_quote: None,
            order_type: None,
        })
    }
}

/// One venue order as a live workspace's fold reads it — parsed by the binary
/// from `QueryOrders`, joined by txid like [`VenueFill`].
#[derive(Debug, Clone, PartialEq)]
pub struct VenueOrder {
    pub progress: OrderProgress,
    pub volume_executed: Decimal,
    pub cost: Decimal,
    pub fee: Decimal,
    /// The average fill price; Kraken reports 0 while nothing has filled.
    pub price: Decimal,
}

/// The ledger event a closed venue order implies, and the instant to stamp it.
#[derive(Debug, Clone)]
pub struct VenueOutcome {
    pub event: AccountEvent,
    /// The venue's close instant, or the fold's wall clock when it named none.
    pub closed_at: DateTime<Utc>,
}

impl Heal {
    /// For a terminal order with executed volume, [`Heal::TradeHistory`]
    /// releases its reservation and [`Heal::TxidFold`] books its aggregate
    /// fill.
    pub fn order_outcome(self, order: &PaperOrder, state: &VenueOrder) -> Option<VenueOutcome> {
        let OrderProgress::Done { closed_at } = state.progress else {
            return None;
        };
        // A negative execution is malformed evidence for either a fill or a
        // cancellation.
        if state.volume_executed < Decimal::ZERO {
            return None;
        }
        let closed_at = closed_at.unwrap_or_else(Utc::now);
        let event = if state.volume_executed > Decimal::ZERO {
            match self {
                Self::TradeHistory => AccountEvent::OrderReservationReleased {
                    order_id: order.id.clone(),
                },
                Self::TxidFold => AccountEvent::OrderFilled {
                    trade: state.fill_of(order, closed_at),
                },
            }
        } else {
            AccountEvent::OrderCancelled {
                order: order.clone(),
            }
        };
        Some(VenueOutcome { event, closed_at })
    }
}

impl VenueOrder {
    fn fill_of(&self, order: &PaperOrder, closed_at: DateTime<Utc>) -> PaperTrade {
        let executed = self.volume_executed;
        // Kraken reports `price` as the average fill price on a closed order;
        // fall back to cost/volume, then to the order's own limit.
        let price = Some(self.price)
            .filter(|p| *p > Decimal::ZERO)
            .or_else(|| self.cost.checked_div(executed))
            .unwrap_or(order.price);
        PaperTrade {
            id: FillId::from(format!("{}:fill", order.id)),
            order_id: order.id.clone(),
            pair: order.pair.clone(),
            base: order.base.clone(),
            quote: order.quote_asset().to_owned(),
            side: order.side,
            volume: executed,
            price,
            fee: self.fee,
            cost: self.cost,
            filled_at: closed_at,
            // A venue fill has no local top-of-book observation behind it.
            reference_quote: None,
            order_type: None,
        }
    }
}

/// Whether the venue may still execute an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderProgress {
    Working,
    /// Closed, cancelled or expired: the venue reports nothing further.
    /// `closed_at` is `None` when it named no close time.
    Done {
        closed_at: Option<DateTime<Utc>>,
    },
}

/// One asset whose folded balance disagrees with the venue beyond dust.
#[derive(Debug, Clone, Serialize)]
pub struct DriftLine {
    pub asset: String,
    #[serde(with = "rust_decimal::serde::str")]
    pub local: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub venue: Decimal,
}

/// Folded state vs a venue snapshot, both sides' assets, dust-tolerant so
/// float-era residue never reads as drift.
pub fn drift(
    local: &BTreeMap<String, Decimal>,
    venue: &BTreeMap<String, Decimal>,
) -> Vec<DriftLine> {
    let assets: BTreeSet<&String> = local.keys().chain(venue.keys()).collect();
    assets
        .into_iter()
        .filter_map(|asset| {
            let ours = local.get(asset).copied().unwrap_or(Decimal::ZERO);
            let theirs = venue.get(asset).copied().unwrap_or(Decimal::ZERO);
            ((ours - theirs).abs() > BALANCE_DUST).then(|| DriftLine {
                asset: asset.clone(),
                local: ours,
                venue: theirs,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_session::manifest::{PaperRef, SessionManifest, SessionWindow};
    use rust_decimal_macros::dec;

    fn write_session(scope: &Path, ordinal: u32, label: Option<&str>, stopped: bool) {
        let manifest = SessionManifest::new(
            format!("s{ordinal}").parse().unwrap(),
            "0.0.0-test".to_string(),
            4242,
            Vec::new(),
            PaperRef {
                starting_balance: dec!(10_000),
                currency: "USD".to_string(),
            },
            SessionWindow {
                session: format!("s{ordinal}"),
                started_at: "2026-01-01T00:00:00Z".parse().unwrap(),
                opening_equity: dec!(10_000),
                opening_complete: true,
                ended_at: stopped.then(|| "2026-01-01T01:00:00Z".parse().unwrap()),
            },
        )
        .with_label(label.map(str::to_string));
        manifest
            .save(&session_file_path(scope, ordinal))
            .expect("fixture session.json");
    }

    #[test]
    fn ordinals_allocate_max_plus_one_and_never_reuse() {
        let scope = tempfile::tempdir().unwrap();
        assert_eq!(allocate(scope.path(), None).unwrap().to_string(), "s1");
        write_session(scope.path(), 1, None, true);
        write_session(scope.path(), 7, None, true);
        assert_eq!(
            allocate(scope.path(), None).unwrap().to_string(),
            "s8",
            "gaps stay gaps; the max drives the next ordinal"
        );
    }

    #[test]
    fn allocate_refuses_a_taken_label() {
        let scope = tempfile::tempdir().unwrap();
        write_session(scope.path(), 1, Some("momentum-r1"), true);
        let err = allocate(scope.path(), Some("momentum-r1")).unwrap_err();
        assert!(matches!(err, WorkspaceError::LabelTaken { .. }), "{err}");
    }

    #[test]
    fn a_crashed_session_never_blocks_the_next_start() {
        let scope = tempfile::tempdir().unwrap();
        // Open window, no recorder lock: aborted, not active.
        write_session(scope.path(), 1, None, false);
        assert!(active(scope.path()).unwrap().is_none());
        assert_eq!(allocate(scope.path(), None).unwrap().to_string(), "s2");
    }

    #[test]
    fn sessions_sort_numerically_not_lexically() {
        let scope = tempfile::tempdir().unwrap();
        for n in [1, 2, 10] {
            write_session(scope.path(), n, None, true);
        }
        let order: Vec<String> = list(scope.path())
            .unwrap()
            .iter()
            .map(|r| r.session.to_string())
            .collect();
        assert_eq!(order, ["s1", "s2", "s10"]);
    }

    #[test]
    fn resolve_latest_ordinal_and_label() {
        let scope = tempfile::tempdir().unwrap();
        write_session(scope.path(), 1, Some("first"), true);
        write_session(scope.path(), 2, None, true);
        let (latest, _) = resolve(scope.path(), &SessionRefSpec::Latest).unwrap();
        assert_eq!(latest.to_string(), "s2");
        let (by_ordinal, _) = resolve(scope.path(), &SessionRefSpec::Ordinal(1)).unwrap();
        assert_eq!(by_ordinal.to_string(), "s1");
        let (by_label, _) =
            resolve(scope.path(), &SessionRefSpec::Label("first".to_string())).unwrap();
        assert_eq!(by_label.to_string(), "s1");
        let err = resolve(scope.path(), &SessionRefSpec::Label("ghost".to_string())).unwrap_err();
        assert!(
            err.to_string().contains("s1 (first)"),
            "the refusal lists what exists: {err}"
        );
    }

    #[test]
    fn a_damaged_session_json_is_a_described_row_never_a_failed_listing() {
        let scope = tempfile::tempdir().unwrap();
        write_session(scope.path(), 1, None, true);
        std::fs::create_dir_all(session_dir(scope.path(), 2)).unwrap();
        std::fs::write(session_file_path(scope.path(), 2), "{ not json").unwrap();
        let runs = list(scope.path()).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[1].status, SessionStatus::Damaged);
        assert!(runs[1].note.is_some());
    }

    #[test]
    fn a_window_ending_at_promotion_is_paper_era_and_one_after_is_live() {
        let promoted: DateTime<Utc> = "2026-01-01T12:00:00Z".parse().unwrap();
        let after: DateTime<Utc> = "2026-01-01T12:00:01Z".parse().unwrap();
        assert!(predates_live(Some(promoted), Some(promoted)));
        assert!(!predates_live(Some(after), Some(promoted)));
        assert!(
            !predates_live(Some(promoted), None),
            "a scope never promoted has no paper era"
        );
    }

    fn venue_fill(txid: &str, time: &str) -> VenueFill {
        VenueFill {
            txid: txid.to_string(),
            order_txid: "OVENUE-1".to_string(),
            pair: "BTCUSD".to_string(),
            side: OrderSide::Buy,
            volume: dec!(0.1),
            price: dec!(50_000),
            fee: dec!(13),
            cost: dec!(5_000),
            time: time.parse().unwrap(),
        }
    }

    fn the_hour() -> FillWindow {
        FillWindow {
            from: "2026-01-01T00:00:00Z".parse().unwrap(),
            to: "2026-01-01T01:00:00Z".parse().unwrap(),
        }
    }

    #[test]
    fn reconcile_twice_appends_nothing() {
        let venue = vec![venue_fill("TVENUE-1", "2026-01-01T00:30:00Z")];
        assert_eq!(missing_fills(&[], &venue, the_hour()).len(), 1);

        // After the first reconcile the fill is on the journal under the
        // venue txid — the second pass must see nothing.
        let folded = vec![PaperTrade {
            id: kraken_paper::FillId::from("TVENUE-1"),
            order_id: kraken_paper::OrderId::from("OVENUE-1"),
            pair: "BTCUSD".to_string(),
            base: "BTC".to_string(),
            quote: "USD".to_string(),
            side: OrderSide::Buy,
            volume: dec!(0.1),
            price: dec!(50_000),
            fee: dec!(13),
            cost: dec!(5_000),
            filled_at: "2026-01-01T00:30:00Z".parse().unwrap(),
            reference_quote: None,
            order_type: None,
        }];
        assert!(missing_fills(&folded, &venue, the_hour()).is_empty());
    }

    /// Regression: whole-second history bounds let a fill half a second after
    /// the stop into the window.
    #[test]
    fn a_fill_half_a_second_past_the_window_is_not_the_sessions() {
        let venue = [
            venue_fill("TAT-START", "2026-01-01T00:00:00Z"),
            venue_fill("TAT-END", "2026-01-01T01:00:00Z"),
            venue_fill("TBEFORE", "2025-12-31T23:59:59.500Z"),
            venue_fill("TAFTER", "2026-01-01T01:00:00.500Z"),
        ];
        let inside: Vec<&str> = missing_fills(&[], &venue, the_hour())
            .iter()
            .map(|fill| fill.txid.as_str())
            .collect();
        assert_eq!(inside, ["TAT-START", "TAT-END"]);
    }

    /// A venue order as QueryOrders answers it, closed at no named time.
    fn done(volume_executed: Decimal, cost: Decimal, fee: Decimal, price: Decimal) -> VenueOrder {
        VenueOrder {
            progress: OrderProgress::Done { closed_at: None },
            volume_executed,
            cost,
            fee,
            price,
        }
    }

    fn mirrored_order() -> PaperOrder {
        PaperOrder::observed(
            OrderId::from("OTXID-000000-0001"),
            OrderSide::Sell,
            &"BTC/USD".parse().unwrap(),
            kraken_paper::spot::PaperOrderType::Limit,
            dec!(0.25),
            Some(dec!(64000)),
            Utc::now(),
        )
    }

    fn fill_of(outcome: Option<VenueOutcome>) -> PaperTrade {
        match outcome.map(|outcome| outcome.event) {
            Some(AccountEvent::OrderFilled { trade }) => trade,
            other => panic!("a closed order with executed volume is a fill: {other:?}"),
        }
    }

    /// A closed order with executed volume becomes a real fill at the venue's
    /// own price and fee — not the limit price the CLI asked for.
    #[test]
    fn a_closed_order_folds_the_venue_price_and_fee() {
        let state = done(dec!(0.25), dec!(16000.0), dec!(41.60), dec!(64001.5));
        let trade = fill_of(Heal::TxidFold.order_outcome(&mirrored_order(), &state));
        assert_eq!(trade.price, dec!(64001.5));
        assert_eq!(trade.fee, dec!(41.60));
        assert_eq!(trade.volume, dec!(0.25));
        assert!(
            trade.reference_quote.is_none(),
            "a venue fill has no local quote behind it"
        );
    }

    #[test]
    fn a_legacy_retail_sell_credits_the_mirrors_usd_balance() {
        let order = PaperOrder {
            pair: "XBTUSD:BTNL".to_owned(),
            quote: "USD:BTNL".to_owned(),
            ..mirrored_order()
        };
        let mut mirror = kraken_paper::spot::PaperState::default();
        mirror.apply(&AccountEvent::Attached(VenueSnapshot {
            balances: BTreeMap::from([("BTC".to_owned(), order.volume)]),
            complete: true,
            anchor: None,
        }));
        let state = done(dec!(0.25), dec!(16000), dec!(40), dec!(64000));
        let trade = fill_of(Heal::TxidFold.order_outcome(&order, &state));
        assert_eq!(trade.quote, "USD");
        mirror.apply(&AccountEvent::OrderSubmitted { order });
        mirror.apply(&AccountEvent::OrderFilled { trade });
        assert_eq!(mirror.balance("USD"), dec!(15960));
        assert!(!mirror.balances().contains_key("USD:BTNL"));
    }

    /// The common partial case: a limit partly fills, the rest is cancelled.
    /// Kraken reports `canceled` with `vol_exec` set, and the executed part is
    /// a real execution that must reach the ledger.
    #[test]
    fn a_cancelled_order_that_partly_filled_still_records_the_fill() {
        let state = done(dec!(0.10), dec!(6400.0), dec!(16.64), dec!(64000));
        let trade = fill_of(Heal::TxidFold.order_outcome(&mirrored_order(), &state));
        assert_eq!(
            trade.volume,
            dec!(0.10),
            "the executed amount, not the order's"
        );
        assert_eq!(trade.cost, dec!(6400.0));
        assert_eq!(trade.fee, dec!(16.64));
    }

    /// Closed with nothing executed is a completed cancel, not a zero fill.
    #[test]
    fn a_closed_order_with_no_execution_is_a_cancel() {
        let state = done(dec!(0), dec!(0), dec!(0), dec!(0));
        for heal in [Heal::TradeHistory, Heal::TxidFold] {
            assert!(matches!(
                heal.order_outcome(&mirrored_order(), &state)
                    .map(|outcome| outcome.event),
                Some(AccountEvent::OrderCancelled { .. })
            ));
        }
    }

    #[test]
    fn invalid_executed_volume_cannot_release_a_reservation() {
        let state = done(dec!(-1), dec!(0), dec!(0), dec!(0));
        for heal in [Heal::TradeHistory, Heal::TxidFold] {
            assert!(
                heal.order_outcome(&mirrored_order(), &state).is_none(),
                "{heal:?}"
            );
        }
    }

    /// A fold long after execution must carry the venue's close time, not the
    /// fold's wall clock — the timeline orders records by their stamp.
    #[test]
    fn a_folded_outcome_is_stamped_at_the_venue_close_time() {
        let expected = DateTime::from_timestamp(1754560000, 250_000_000).unwrap();
        let state = VenueOrder {
            progress: OrderProgress::Done {
                closed_at: Some(expected),
            },
            ..done(dec!(0.25), dec!(16000.0), dec!(41.60), dec!(64001.5))
        };
        let outcome = Heal::TxidFold.order_outcome(&mirrored_order(), &state);
        assert_eq!(outcome.as_ref().map(|o| o.closed_at), Some(expected));
        assert_eq!(
            fill_of(outcome).filled_at,
            expected,
            "the trade carries the same instant"
        );
    }

    /// A partial fill stays open: recording the whole volume would overstate
    /// the position, and the ledger has no partial-fill event.
    #[test]
    fn a_partially_filled_order_stays_open() {
        let state = VenueOrder {
            progress: OrderProgress::Working,
            ..done(dec!(0.10), dec!(6400.0), dec!(16.64), dec!(64000))
        };
        for heal in [Heal::TradeHistory, Heal::TxidFold] {
            assert!(heal.order_outcome(&mirrored_order(), &state).is_none());
        }
    }

    /// Regression: an unreachable venue yields an empty `complete: false`
    /// snapshot. The heal must not adopt it — doing so durably wipes the
    /// master journal and closes `session stop` at near-zero equity.
    #[test]
    fn a_heal_keeps_balances_when_the_venue_snapshot_is_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = PaperAccount::open_at(
            dir.path().join("journal.jsonl"),
            kraken_paper::spot::account::Origin::Cli,
        )
        .unwrap();
        account
            .fund(kraken_paper::spot::PaperConfig {
                balance: dec!(10_000),
                currency: "USD".to_string(),
                fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                slippage_rate: kraken_paper::Rate::try_from(dec!(0)).unwrap(),
            })
            .unwrap();
        let before = account.state().unwrap().balances().clone();

        heal_window(&mut account, &[], VenueSnapshot::unread(), the_hour()).unwrap();

        assert_eq!(
            account.state().unwrap().balances(),
            &before,
            "an incomplete venue snapshot must never overwrite the journal balances"
        );
    }

    #[test]
    fn drift_ignores_dust_and_reports_both_sides() {
        let local: BTreeMap<String, Decimal> =
            [("USD".to_string(), dec!(100)), ("BTC".to_string(), dec!(1))]
                .into_iter()
                .collect();
        let venue: BTreeMap<String, Decimal> = [
            ("USD".to_string(), dec!(100.0000000000001)),
            ("ETH".to_string(), dec!(2)),
        ]
        .into_iter()
        .collect();
        let lines = drift(&local, &venue);
        let assets: Vec<&str> = lines.iter().map(|l| l.asset.as_str()).collect();
        assert_eq!(
            assets,
            ["BTC", "ETH"],
            "USD residue is dust, both-side assets report"
        );
    }
}
