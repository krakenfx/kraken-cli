//! Event-sourced paper-account storage.
//!
//! The locked journal is authoritative. Projection changes follow durable
//! appends, keeping each read-decide-write command atomic across processes.

use super::{
    AccountEvent, CommandEntry, FillSource, PaperConfig, PaperOrder, PaperState, Quotes, Result,
    SpotError, VenueSnapshot,
};
use chrono::{DateTime, Utc};
use kraken_recording::{
    JsonlSink, Sink, Source,
    paper::{journal, replay},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Highest supported journal version. Skipping a newer state event would
/// corrupt the projection, so financial readers refuse the journal.
pub const RECORD_VERSION: u32 = 3;

// Older readers assume a single fee rate on v1.
const FEE_TERMS_VERSION: u32 = 2;
const RESERVATION_RELEASE_VERSION: u32 = 3;

fn record_version_default() -> u32 {
    FEE_TERMS_VERSION
}

/// Where a command entered the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Cli,
    Mcp,
}

/// One `events.jsonl` line: a versioned, stamped envelope around an event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    #[serde(default = "record_version_default")]
    pub v: u32,
    /// Append instant — the authoritative time of `Reset` epochs and
    /// cancellations (submissions and fills carry their own stamps).
    pub ts: DateTime<Utc>,
    pub origin: Origin,
    #[serde(flatten)]
    pub event: AccountEvent,
}

impl AccountRecord {
    /// Stamp an event with the journal version required to fold it correctly.
    pub fn new(ts: DateTime<Utc>, origin: Origin, event: AccountEvent) -> Self {
        let v = match event {
            AccountEvent::OrderReservationReleased { .. } => RESERVATION_RELEASE_VERSION,
            _ => FEE_TERMS_VERSION,
        };
        Self {
            v,
            ts,
            origin,
            event,
        }
    }

    /// Written by a newer build: folding past it would corrupt balances.
    pub fn is_newer(&self) -> bool {
        self.v > RECORD_VERSION
    }
}

/// A locked journal and its live projection.
///
/// Initialization is journal state, not file existence.
pub struct PaperAccount {
    origin: Origin,
    sink: JsonlSink<AccountRecord>,
    /// The live state: replayed once at open, advanced by every append.
    projection: Projection,
}

impl PaperAccount {
    /// Locks before replay so corruption and version errors fail at open.
    pub fn open_at(log_path: PathBuf, origin: Origin) -> Result<Self> {
        let sink = journal(log_path.clone())?;
        Ok(Self {
            origin,
            sink,
            projection: Projection::replay(log_path)?,
        })
    }

    /// Whether an `Initialized`/`Reset` epoch is on the record — an existing
    /// but epoch-less journal (a crashed first init) reads as uninitialized.
    pub fn is_initialized(&self) -> bool {
        self.projection.state().is_some()
    }

    /// The live state, or "not initialized" when no epoch is on the record.
    /// Callers clone the borrow to draft decisions; the projection itself
    /// advances only through appends.
    pub fn state(&self) -> Result<&PaperState> {
        self.projection.state().ok_or(SpotError::NotInitialized)
    }

    /// [`Self::state`], releasing the journal's lock.
    pub fn into_state(self) -> Result<PaperState> {
        self.projection
            .into_state()
            .ok_or(SpotError::NotInitialized)
    }

    /// When the journal's fills stopped being simulated: the instant of its
    /// switch to venue fills, or `None` for one never promoted.
    pub fn live_since(&self) -> Option<DateTime<Utc>> {
        self.projection.live_since
    }

    /// The orders resting on the record; none before the first epoch.
    pub fn resting_orders(&self) -> &[PaperOrder] {
        self.projection
            .state()
            .map_or(&[], |state| state.open_orders())
    }

    /// Fill the resting orders `quotes` cross, stamped `at`, and return how
    /// many filled. A fill enters the state only once it is durable, so a
    /// failed append leaves the orders open for the next settle.
    pub fn settle(&mut self, quotes: &Quotes, at: DateTime<Utc>) -> Result<usize> {
        let Some(state) = self.projection.state() else {
            return Ok(0);
        };
        let fills = state.decide_pending_fills(quotes, at);
        if fills.is_empty() {
            return Ok(0);
        }
        let events = fills
            .into_iter()
            .map(|trade| AccountEvent::OrderFilled { trade })
            .collect();
        let records = self.stamp_at(events, at);
        self.append(&records)?;
        Ok(records.len())
    }

    /// The first epoch, refused once one is on the record.
    pub fn fund(&mut self, config: PaperConfig) -> Result<()> {
        self.open_epoch(AccountEvent::Initialized(config))
    }

    /// A live journal's first epoch: the venue's balances as first observed.
    pub fn attach(&mut self, snapshot: VenueSnapshot) -> Result<()> {
        self.open_epoch(AccountEvent::Attached(snapshot))
    }

    fn open_epoch(&mut self, event: AccountEvent) -> Result<()> {
        if self.is_initialized() {
            return Err(SpotError::AlreadyInitialized);
        }
        let records = self.stamp(vec![event]);
        self.append(&records)
    }

    /// A new epoch on `config`, audited as `command`. History stays on the
    /// record: a reset starts over, it never erases.
    pub fn reset(&mut self, config: PaperConfig, command: &str) -> Result<()> {
        let entry = terms_entry(command, &config);
        self.commit(vec![AccountEvent::Reset(config)], entry)
    }

    /// Hand the ledger to the venue: the fill-source divide and the epoch
    /// that starts live accounting land as one batch, since a half-landed
    /// promotion would leave a still-simulated journal claiming venue fills.
    pub fn promote(&mut self, config: PaperConfig, command: &str) -> Result<()> {
        self.state()?;
        let entry = terms_entry(command, &config);
        self.commit(
            vec![
                AccountEvent::FillSourceChanged {
                    from: FillSource::Simulated,
                    to: FillSource::Venue,
                },
                AccountEvent::Reset(config),
            ],
            entry,
        )
    }

    /// Wrap events in records stamped with one append instant — one shared
    /// instant per batch, so within-batch order is file position on replay.
    #[must_use]
    pub fn stamp(&self, events: Vec<AccountEvent>) -> Vec<AccountRecord> {
        self.stamp_at(events, Utc::now())
    }

    /// [`stamp`](Self::stamp) with a caller-chosen instant. For fills folded
    /// lazily from a recorded tape: the record must carry the fill's
    /// session-time instant, not the fold's wall clock, or the timeline
    /// would order every folded fill at command time.
    #[must_use]
    pub fn stamp_at(&self, events: Vec<AccountEvent>, ts: DateTime<Utc>) -> Vec<AccountRecord> {
        events
            .into_iter()
            .map(|event| AccountRecord::new(ts, self.origin, event))
            .collect()
    }

    /// Commits events and their post-apply audit as one durable batch.
    pub fn commit(&mut self, events: Vec<AccountEvent>, mut entry: CommandEntry) -> Result<()> {
        let at = Utc::now();
        let mut records = self.stamp_at(events, at);
        let mut next = self.projection.clone();
        for record in &records {
            next.apply(record)?;
        }
        entry.balances = next.state().map(|state| state.balances().clone());
        let audit = self.stamp_at(vec![AccountEvent::Command(entry)], at);
        for record in &audit {
            next.apply(record)?;
        }
        records.extend(audit);
        self.sink.record(&records)?;
        self.projection = next;
        Ok(())
    }

    /// Append one fsync'd batch, then advance the live projection — an event
    /// enters state only once it is on the record. The epoch gate is the
    /// command layer's check, race-free because this handle holds the
    /// journal's only lock.
    pub fn append(&mut self, records: &[AccountRecord]) -> Result<()> {
        self.sink.record(records)?;
        for record in records {
            self.projection.apply(record)?;
        }
        Ok(())
    }

    /// Append for observational entries: a failure is warned, never surfaced
    /// — audit must not shadow the command's own result.
    pub fn audit(&mut self, records: &[AccountRecord]) {
        if let Err(err) = self.sink.record(records) {
            tracing::warn!(error = %err, "failed to append account audit entry");
            return;
        }
        for record in records {
            // Our own records carry a supported version, so apply can only
            // refuse foreign input — warn, never surface.
            if let Err(err) = self.projection.apply(record) {
                tracing::warn!(error = %err, "audit record not applied to the live projection");
            }
        }
    }
}

/// [`PaperAccount::live_since`] of the journal at `log_path`, read without the
/// writer lock or a state fold, so it never fails "in use" beside a writer. A
/// torn tail from a concurrent append is left out; an absent journal is `None`.
pub fn live_since_at(log_path: PathBuf) -> Result<Option<DateTime<Utc>>> {
    let mut live_since = None;
    if let Some(source) = replay(log_path) {
        for record in source.read()? {
            ensure_supported(&record)?;
            if let AccountEvent::FillSourceChanged {
                to: FillSource::Venue,
                ..
            } = record.event
            {
                live_since = Some(record.ts);
            }
        }
    }
    Ok(live_since)
}

/// A newer-versioned record is a hard error: skipping a state event would
/// corrupt balances.
fn ensure_supported(record: &AccountRecord) -> Result<()> {
    if record.is_newer() {
        return Err(SpotError::NewerJournal {
            found: record.v,
            supported: RECORD_VERSION,
        });
    }
    Ok(())
}

/// The audit entry of a command that sets an epoch's terms.
fn terms_entry(command: &str, config: &PaperConfig) -> CommandEntry {
    CommandEntry {
        name: command.to_owned(),
        balance: Some(config.balance),
        currency: Some(config.currency.clone()),
        maker_fee_rate: Some(config.fees.maker().get()),
        taker_fee_rate: Some(config.fees.taker().get()),
        slippage_rate: Some(config.slippage_rate.get()),
        ..CommandEntry::default()
    }
}

/// The journal's live read model: state replayed one record at a time.
///
/// The open-time replay and every later append advance the same
/// [`Projection::apply`], so the two cannot drift.
#[derive(Debug, Default, Clone)]
struct Projection {
    state: PaperState,
    /// Set by an `Initialized`/`Reset` epoch — replaying nothing must not
    /// conjure the default account.
    initialized: bool,
    /// The record time of the last switch to venue fills.
    live_since: Option<DateTime<Utc>>,
}

impl Projection {
    /// Every committed record at `log_path`, folded; none when it is absent.
    fn replay(log_path: PathBuf) -> Result<Self> {
        let mut projection = Self::default();
        if let Some(source) = replay(log_path) {
            for record in source.read()? {
                projection.apply(&record)?;
            }
        }
        Ok(projection)
    }

    /// Advance by one record: an unknown event kind is warned and skipped.
    fn apply(&mut self, record: &AccountRecord) -> Result<()> {
        ensure_supported(record)?;
        match &record.event {
            // An attached journal is a usable account: the venue snapshot is
            // its epoch. A mid-window `Reconciled` deliberately does NOT
            // initialize — reconciliation refines an account, never opens one.
            AccountEvent::Initialized(_) | AccountEvent::Reset(_) | AccountEvent::Attached(_) => {
                self.initialized = true
            }
            AccountEvent::FillSourceChanged {
                to: FillSource::Venue,
                ..
            } => self.live_since = Some(record.ts),
            AccountEvent::Unknown => {
                tracing::warn!(ts = %record.ts, "skipping unknown account event kind (newer build?)");
            }
            _ => {}
        }
        self.state.apply(&record.event);
        Ok(())
    }

    /// The replayed state, or `None` when no epoch is on the record.
    fn state(&self) -> Option<&PaperState> {
        self.initialized.then_some(&self.state)
    }

    fn into_state(self) -> Option<PaperState> {
        self.initialized.then_some(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        OrderId, Rate,
        spot::{
            CommandEntry, PaperConfig, PaperTrade,
            fixtures::{command, costless, mirror, rate, read_journal},
        },
    };
    use kraken_core::OrderSide;
    use rust_decimal_macros::dec;
    use std::io::Write;

    fn open(dir: &tempfile::TempDir) -> PaperAccount {
        PaperAccount::open_at(dir.path().join("events.jsonl"), Origin::Cli).unwrap()
    }

    fn btc_buy(state: &PaperState) -> PaperTrade {
        state
            .decide_market_order(
                OrderSide::Buy,
                &"BTCUSD".parse().unwrap(),
                dec!(0.1),
                crate::Quote {
                    ask: dec!(50_000.0),
                    bid: dec!(49_900.0),
                },
                Utc::now(),
            )
            .unwrap()
    }

    /// Promotion is what ends the simulated era: a read of the journal dates
    /// it, and one never promoted has none.
    #[test]
    fn a_promoted_journal_dates_its_switch_to_venue_fills() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut account = open(&dir);
        account.fund(costless(dec!(1_000), "USD")).unwrap();
        assert_eq!(live_since_at(path.clone()).unwrap(), None);
        account
            .promote(costless(dec!(1_000), "USD"), "workspace promote")
            .unwrap();

        let promoted = read_journal(&path)
            .into_iter()
            .find(|record| matches!(record.event, AccountEvent::FillSourceChanged { .. }))
            .expect("the switch is on the record");
        assert_eq!(live_since_at(path).unwrap(), Some(promoted.ts));
        assert_eq!(
            account.live_since(),
            Some(promoted.ts),
            "the open handle agrees"
        );
    }

    /// The lock-free read refuses a newer build's journal like the fold does.
    #[test]
    fn the_lock_free_promotion_read_refuses_a_newer_journal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"v":99,"ts":"2026-01-01T00:00:00Z","origin":"cli","event":"initialized","#,
                r#""balance":"500.0","currency":"USD","fee_rate":"0.0","slippage_rate":"0.0"}"#,
                "\n"
            ),
        )
        .unwrap();

        let err = live_since_at(path).unwrap_err();

        assert!(
            matches!(err, SpotError::NewerJournal { found: 99, .. }),
            "{err}"
        );
    }

    /// Regression: the promotion date was read under the writer lock, so a
    /// read beside a running session or order failed "in use".
    #[test]
    fn a_snapshot_reads_beside_a_writer_holding_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut writer = open(&dir);
        writer.fund(costless(dec!(1_000), "USD")).unwrap();
        writer
            .promote(costless(dec!(1_000), "USD"), "workspace promote")
            .unwrap();
        // A concurrent append caught mid-write: its line has no newline yet.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b"{\"v\":1,\"ts\":\"2026").unwrap();

        let live_since = live_since_at(path).expect("no lock taken, torn tail left out");

        assert!(live_since.is_some());
        drop(writer);
    }

    /// The guard is the account's own, so no caller can land a promotion on
    /// a journal that has no epoch.
    #[test]
    fn promote_refuses_a_journal_without_an_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        let err = account
            .promote(costless(dec!(1_000), "USD"), "workspace promote")
            .unwrap_err();
        assert!(matches!(err, SpotError::NotInitialized), "{err}");
        drop(account);
        let written = std::fs::metadata(dir.path().join("events.jsonl")).map_or(0, |m| m.len());
        assert_eq!(written, 0, "nothing reached the record");
    }

    #[test]
    fn busy_account_rejects_a_second_open_with_in_use() {
        // While a command's handle holds the account, a concurrent open is
        // rejected outright — fail-fast at the account layer, not just the lock.
        let dir = tempfile::tempdir().unwrap();
        let _held = open(&dir); // a command mid-flight, lock spanning its lifetime

        // `PaperAccount` is deliberately non-Debug, so match rather than unwrap_err.
        let err = match PaperAccount::open_at(dir.path().join("events.jsonl"), Origin::Cli) {
            Ok(_) => panic!("busy account must be rejected"),
            Err(e) => e,
        };
        // The lock refusal is the store's, surfaced transparently — pinned as
        // `Journal(Rejected)` so the binary's bridge lands it on `validation`.
        assert!(matches!(
            err,
            SpotError::Journal(kraken_recording::Error::Rejected(_))
        ));
        assert!(err.to_string().contains("in use"), "got: {err}");
    }

    /// A fresh replay must reproduce the working state exactly, timestamps
    /// included — the core event-sourcing invariant.
    #[test]
    fn replay_reproduces_committed_state_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        let mut state = PaperState::default();

        let init = account.stamp(vec![AccountEvent::Initialized(costless(
            dec!(10_000.0),
            "USD",
        ))]);
        for r in &init {
            state.apply(&r.event);
        }
        account.append(&init).unwrap();
        // Re-open as every real command does; drop first to release the lock.
        drop(account);
        let mut account = open(&dir);

        let order = state
            .decide_limit_order(
                OrderSide::Buy,
                &"BTCUSD".parse().unwrap(),
                dec!(0.1),
                dec!(45_000.0),
                Utc::now(),
            )
            .unwrap();
        let submit = account.stamp(vec![AccountEvent::OrderSubmitted { order }]);
        for r in &submit {
            state.apply(&r.event);
        }
        account.append(&submit).unwrap();

        let trade = state
            .decide_market_order(
                OrderSide::Buy,
                &"ETHUSD".parse().unwrap(),
                dec!(1.0),
                crate::Quote {
                    ask: dec!(2_000.0),
                    bid: dec!(1_999.0),
                },
                Utc::now(),
            )
            .unwrap();
        let fill = account.stamp(vec![AccountEvent::OrderFilled { trade }]);
        for r in &fill {
            state.apply(&r.event);
        }
        account.append(&fill).unwrap();

        let cancel = state.decide_cancel(&OrderId::from("PAPER-00001")).unwrap();
        let cancelled = account.stamp(vec![AccountEvent::OrderCancelled { order: cancel }]);
        for r in &cancelled {
            state.apply(&r.event);
        }
        account.append(&cancelled).unwrap();

        // Both the live projection and a fresh open's replay must equal the
        // state the commands built.
        let live = account.state().unwrap().clone();
        drop(account); // release the lock so the fresh open below succeeds
        let reopened = open(&dir);
        let fresh = reopened.state().unwrap().clone();
        for replayed in [live, fresh] {
            assert_eq!(
                replayed, state,
                "replay(journal) must equal the state the commands built"
            );
            assert_eq!(replayed.filled_trades().len(), 1);
            assert_eq!(replayed.cancelled_orders().len(), 1);
            assert!(replayed.open_orders().is_empty());
        }
    }

    /// The exactness invariant beyond the f64 wire: a fill whose money
    /// carries more significant digits than a JSON double survives the
    /// journal round-trip bit-for-bit. Regression for the `serde-float`
    /// journal (cost 6179.0266686284136 used to reload as …628414).
    #[test]
    fn replay_stays_exact_beyond_f64_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account
            .append(&account.stamp(vec![AccountEvent::Initialized(PaperConfig {
                fees: crate::spot::FeeRates::DEFAULT,
                slippage_rate: rate(dec!(0.001)),
                ..costless(dec!(10_000.0), "USD")
            })]))
            .unwrap();
        drop(account);
        let mut account = open(&dir);

        // 0.12345678 × 50_000.12 × 1.001 = 6179.0266686284136 — 17
        // significant digits, not representable as an f64.
        let trade = account
            .state()
            .unwrap()
            .decide_market_order(
                OrderSide::Buy,
                &"BTCUSD".parse().unwrap(),
                dec!(0.12345678),
                crate::Quote {
                    ask: dec!(50_000.12),
                    bid: dec!(49_999.88),
                },
                Utc::now(),
            )
            .unwrap();
        let expected_cost = trade.cost;
        assert_eq!(expected_cost, dec!(6179.0266686284136));
        account
            .append(&account.stamp(vec![AccountEvent::OrderFilled { trade }]))
            .unwrap();

        let live = account.state().unwrap().clone();
        drop(account);
        let fresh = open(&dir).state().unwrap().clone();
        for state in [&live, &fresh] {
            assert_eq!(state.filled_trades()[0].cost, expected_cost);
        }
        assert_eq!(
            fresh, live,
            "a fresh replay must equal the live projection, digits included"
        );
    }

    #[test]
    fn observational_events_do_not_change_the_replay() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account
            .append(&account.stamp(vec![AccountEvent::Initialized(costless(
                dec!(500.0),
                "USD",
            ))]))
            .unwrap();
        drop(account);
        let mut account = open(&dir);
        let before = account.state().unwrap().clone();

        account.audit(&account.stamp(vec![AccountEvent::Command(command("status"))]));
        assert_eq!(account.state().unwrap(), &before);
    }

    #[test]
    fn reset_starts_a_new_epoch_and_history_survives_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = PaperState::default();

        // A fresh handle per commit, as every real command runs.
        let commit = |state: &mut PaperState, event: AccountEvent| {
            let mut account = open(&dir);
            let records = account.stamp(vec![event]);
            for r in &records {
                state.apply(&r.event);
            }
            account.append(&records).unwrap();
        };

        commit(
            &mut state,
            AccountEvent::Initialized(costless(dec!(10_000.0), "USD")),
        );
        let trade = btc_buy(&state);
        commit(&mut state, AccountEvent::OrderFilled { trade });
        commit(
            &mut state,
            AccountEvent::Reset(costless(dec!(10_000.0), "USD")),
        );

        // Post-reset the replayed state is fresh — and order ids restart.
        let account = open(&dir);
        let replayed = account.state().unwrap();
        assert!(replayed.filled_trades().is_empty());
        let next = replayed
            .decide_limit_order(
                OrderSide::Buy,
                &"BTCUSD".parse().unwrap(),
                dec!(0.01),
                dec!(40_000.0),
                Utc::now(),
            )
            .unwrap();
        assert_eq!(
            next.id.as_str(),
            "PAPER-00001",
            "reset restarts the id epoch"
        );

        // But the pre-reset fill is still on the record for replay.
        let fills = read_journal(&dir.path().join("events.jsonl"))
            .iter()
            .filter(|r| matches!(r.event, AccountEvent::OrderFilled { .. }))
            .count();
        assert_eq!(fills, 1, "history must survive reset in the log");
    }

    #[test]
    fn empty_log_is_not_an_initialized_account() {
        // A crash before init's first durable line leaves an empty log — that
        // must read as uninitialized, never as a conjured default account.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(&path, "").unwrap();
        let account = PaperAccount::open_at(path, Origin::Cli).unwrap();
        assert!(!account.is_initialized());
        let err = account.state().unwrap_err();
        assert!(err.to_string().contains("not initialized"), "got: {err}");
    }

    #[test]
    fn crashed_first_init_recovers_on_reinit() {
        // Torn-only fragment (crash mid first append): reads as uninitialized,
        // and a re-run init appends a clean epoch over the repaired log.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(&path, "{\"v\":1,\"ts\":\"2026").unwrap();
        let mut account = PaperAccount::open_at(path, Origin::Cli).unwrap();
        assert!(!account.is_initialized());

        account
            .append(&account.stamp(vec![AccountEvent::Initialized(costless(
                dec!(5_000.0),
                "USD",
            ))]))
            .unwrap();
        let state = account.state().unwrap();
        assert_eq!(state.balances().get("USD"), Some(&dec!(5_000.0)));
    }

    #[test]
    fn concurrent_init_is_rejected_at_open_not_interleaved() {
        // Two processes race `paper init`: the loser is rejected "in use" at
        // open — no unlocked window in which to stack a second epoch.
        let dir = tempfile::tempdir().unwrap();
        let mut winner = open(&dir);
        let err = match PaperAccount::open_at(dir.path().join("events.jsonl"), Origin::Cli) {
            Ok(_) => panic!("second open must be rejected while the first is held"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("in use"), "got: {err}");

        winner
            .append(&winner.stamp(vec![AccountEvent::Initialized(costless(
                dec!(5_000.0),
                "USD",
            ))]))
            .unwrap();
        drop(winner);
        let survivor = open(&dir);
        let state = survivor.state().unwrap();
        assert_eq!(state.balances().get("USD"), Some(&dec!(5_000.0)));
    }

    #[test]
    fn audit_only_log_stays_uninitialized() {
        // Observational records appended to an epoch-less log (the failure
        // audit path) must not flip the account to initialized.
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account.audit(&account.stamp(vec![AccountEvent::Command(command("status"))]));
        assert!(!account.is_initialized());
    }

    #[test]
    fn append_repairs_a_torn_tail_instead_of_gluing() {
        // An append must not glue onto a crash fragment — that would turn a
        // recoverable torn tail into a malformed interior line.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut account = PaperAccount::open_at(path.clone(), Origin::Cli).unwrap();
        account
            .append(&account.stamp(vec![AccountEvent::Initialized(costless(
                dec!(500.0),
                "USD",
            ))]))
            .unwrap();
        drop(account);
        let mut account = PaperAccount::open_at(path.clone(), Origin::Cli).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b"{\"v\":1,\"ts\":\"2026").unwrap();
        drop(file);

        account.audit(&account.stamp(vec![AccountEvent::Command(command("status"))]));
        // Every line parses: the fragment was truncated, not glued onto.
        assert_eq!(read_journal(&path).len(), 2);
        assert!(account.state().is_ok());
    }

    #[test]
    fn torn_tail_does_not_corrupt_the_replay() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account
            .append(&account.stamp(vec![AccountEvent::Initialized(costless(
                dec!(500.0),
                "USD",
            ))]))
            .unwrap();
        let path = dir.path().join("events.jsonl");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b"{\"v\":1,\"ts\":\"2026").unwrap();
        drop(file);

        // The fragment is never parsed: the replay sees only clean lines.
        drop(account);
        let account = open(&dir);
        let state = account.state().unwrap();
        assert_eq!(state.balances().get("USD"), Some(&dec!(500.0)));
        assert_eq!(read_journal(&path).len(), 1);
    }

    #[test]
    fn unknown_event_kind_is_tolerated_by_the_replay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"v":1,"ts":"2026-01-01T00:00:00Z","origin":"cli","event":"initialized","balance":"500.0","currency":"USD","fee_rate":"0.0","slippage_rate":"0.0"}"#,
                "\n",
                r#"{"v":1,"ts":"2026-01-01T00:00:01Z","origin":"mcp","event":"margin_call_simulated","severity":"high"}"#,
                "\n"
            ),
        )
        .unwrap();
        let account = PaperAccount::open_at(path, Origin::Cli).unwrap();
        let state = account.state().unwrap();
        assert_eq!(state.balances().get("USD"), Some(&dec!(500.0)));
    }

    #[test]
    fn newer_record_version_is_rejected_at_open() {
        // A newer build's journal refuses the whole handle at open — no
        // command can half-use it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(
            &path,
            format!(
                r#"{{"v":{},"ts":"2026-01-01T00:00:00Z","origin":"cli","event":"initialized","balance":"500.0","currency":"USD","fee_rate":"0.0","slippage_rate":"0.0"}}"#,
                RECORD_VERSION + 1
            ) + "\n",
        )
        .unwrap();
        let err = match PaperAccount::open_at(path, Origin::Cli) {
            Ok(_) => panic!("newer journal must be rejected at open"),
            Err(e) => e,
        };
        assert!(
            matches!(err, SpotError::NewerJournal { .. }),
            "got: {err:?}"
        );
    }

    #[test]
    fn a_v3_reservation_release_replays_once_among_v2_events() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account.attach(mirror(&[("USD", dec!(1_000))])).unwrap();
        let order_id = OrderId::from("O-RELEASE");
        let pair = "BTC/USD".parse().unwrap();
        let events =
            [order_id.clone(), OrderId::from("O-OPEN")].map(|id| AccountEvent::OrderSubmitted {
                order: PaperOrder::observed(
                    id,
                    OrderSide::Buy,
                    &pair,
                    crate::spot::PaperOrderType::Limit,
                    dec!(1),
                    Some(dec!(100)),
                    Utc::now(),
                ),
            });
        account.append(&account.stamp(events.into())).unwrap();
        assert_eq!(account.state().unwrap().reserved("USD"), dec!(200));
        let release = AccountEvent::OrderReservationReleased { order_id };
        account
            .commit(vec![release.clone(), release], command("order cancel-all"))
            .unwrap();
        drop(account);

        let records = read_journal(&dir.path().join("events.jsonl"));
        assert_eq!(
            records.iter().map(|r| r.v).collect::<Vec<_>>(),
            [2, 2, 2, 3, 3, 2]
        );
        let state = open(&dir).into_state().unwrap();
        assert_eq!(state.open_orders().len(), 1);
        assert_eq!(state.open_orders()[0].id.as_str(), "O-OPEN");
        assert_eq!(state.reserved("USD"), dec!(100));
        assert_eq!(state.balance("USD"), dec!(1_000));
        assert!(state.cancelled_orders().is_empty());
        assert!(state.filled_trades().is_empty());
    }

    #[test]
    fn init_on_an_initialized_account_is_rejected() {
        // A gated append on an initialized journal refuses instead of stacking
        // a second epoch; racing handles are already rejected at open.
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account.fund(costless(dec!(1_000.0), "USD")).unwrap();
        let err = account.fund(costless(dec!(2_000.0), "USD")).unwrap_err();
        assert!(
            err.to_string().contains("already initialized"),
            "got: {err}"
        );
        assert_eq!(
            account.state().unwrap().balances().get("USD"),
            Some(&dec!(1_000.0))
        );
    }

    #[test]
    fn commit_stamps_audit_balances_and_advances_the_projection() {
        // Commit appends the events plus a Command audit entry carrying
        // post-apply balances; the live projection reflects the batch at once.
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        account
            .commit(
                vec![AccountEvent::Initialized(costless(dec!(1_000.0), "USD"))],
                command("init"),
            )
            .unwrap();

        assert_eq!(
            account.state().unwrap().balances().get("USD"),
            Some(&dec!(1_000.0))
        );
        let records = read_journal(&dir.path().join("events.jsonl"));
        assert_eq!(records.len(), 2, "events + one audit entry");
        match &records[1].event {
            AccountEvent::Command(entry) => {
                let balances = entry.balances.as_ref().expect("audit carries balances");
                assert_eq!(balances.get("USD"), Some(&dec!(1_000.0)));
            }
            other => panic!("last record must be the audit entry, got {other:?}"),
        }
    }

    #[test]
    fn records_carry_no_secret_shaped_fields() {
        let dir = tempfile::tempdir().unwrap();
        let account = open(&dir);
        let records = account.stamp(vec![
            AccountEvent::Initialized(costless(dec!(10_000.0), "USD")),
            AccountEvent::Command(CommandEntry {
                name: "buy".into(),
                pair: Some("BTCUSD".into()),
                ..CommandEntry::default()
            }),
        ]);
        for record in &records {
            let json = serde_json::to_string(record).unwrap();
            for needle in ["api_key", "api_secret", "password", "otp", "token"] {
                assert!(!json.contains(needle), "{needle} in {json}");
            }
        }
    }

    #[test]
    fn attached_snapshot_initializes_and_sets_balances() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        assert!(!account.is_initialized(), "no epoch yet");

        let snapshot = mirror(&[("USD", dec!(123.45))]);
        let records = account.stamp(vec![AccountEvent::Attached(snapshot)]);
        account.append(&records).unwrap();

        let state = account.state().expect("an attached journal is usable");
        assert_eq!(state.balances()["USD"], dec!(123.45));
    }

    /// The window-anchor contract: a snapshot carrying `equity`
    /// re-anchors P&L at that value; a plain mirror snapshot leaves the
    /// anchor untouched.
    #[test]
    fn attached_equity_re_anchors_starting_balance_and_plain_attach_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        let records = account.stamp(vec![AccountEvent::Initialized(costless(
            dec!(10_000.0),
            "USD",
        ))]);
        account.append(&records).unwrap();

        let plain = mirror(&[("USD", dec!(9_000.0))]);
        let records = account.stamp(vec![AccountEvent::Attached(plain)]);
        account.append(&records).unwrap();
        assert_eq!(
            account.state().unwrap().starting_balance(),
            dec!(10_000.0),
            "a mirror attach observes balances, never the anchor"
        );

        let anchored = VenueSnapshot {
            anchor: Some(crate::spot::WindowAnchor {
                equity: dec!(9_123.45),
                currency: "USD".to_string(),
                fees: crate::spot::FeeRates::flat(rate(dec!(0.0))),
                slippage_rate: rate(dec!(0.0)),
            }),
            ..mirror(&[("USD", dec!(9_000.0))])
        };
        let records = account.stamp(vec![AccountEvent::Attached(anchored)]);
        account.append(&records).unwrap();
        let state = account.state().unwrap();
        assert_eq!(state.starting_balance(), dec!(9_123.45));
        assert_eq!(state.starting_currency(), "USD");
    }

    /// A window-opening snapshot restores the account's rates, so a scoring
    /// window folded from it reports them rather than the type defaults — the
    /// `Initialized`/`Reset` that set them lies before the window. A plain
    /// mirror attach carries no rates and must leave them untouched.
    #[test]
    fn attached_rates_restore_into_the_folded_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        let mut init = costless(dec!(10_000.0), "USD");
        init.fees = crate::spot::FeeRates::new(rate(dec!(0.004)), rate(dec!(0.005)));
        init.slippage_rate = rate(dec!(0.003));
        account
            .append(&account.stamp(vec![AccountEvent::Initialized(init)]))
            .unwrap();

        // A plain mirror attach (no rates) leaves the account's rates intact.
        let plain = mirror(&[("USD", dec!(10_000.0))]);
        account
            .append(&account.stamp(vec![AccountEvent::Attached(plain)]))
            .unwrap();
        let state = account.state().unwrap();
        assert_eq!(
            state.fees(),
            crate::spot::FeeRates::new(rate(dec!(0.004)), rate(dec!(0.005))),
            "plain attach must not clear rates"
        );
        assert_eq!(state.slippage_rate().get(), dec!(0.003));

        // A window opener carrying rates re-anchors them (a mid-window reset
        // could have changed them; the opener re-establishes the window's).
        let opener = VenueSnapshot {
            anchor: Some(crate::spot::WindowAnchor {
                equity: dec!(10_000.0),
                currency: "USD".to_string(),
                fees: crate::spot::FeeRates::new(rate(dec!(0.001)), rate(dec!(0.0015))),
                slippage_rate: rate(dec!(0.002)),
            }),
            ..mirror(&[("USD", dec!(10_000.0))])
        };
        account
            .append(&account.stamp(vec![AccountEvent::Attached(opener)]))
            .unwrap();
        let state = account.state().unwrap();
        assert_eq!(
            state.fees(),
            crate::spot::FeeRates::new(rate(dec!(0.001)), rate(dec!(0.0015)))
        );
        assert_eq!(state.slippage_rate().get(), dec!(0.002));
    }

    #[test]
    fn reconciled_overwrites_balances_without_clearing_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        let records = account.stamp(vec![AccountEvent::Initialized(costless(
            dec!(10_000.0),
            "USD",
        ))]);
        account.append(&records).unwrap();
        let trade = btc_buy(account.state().unwrap());
        account
            .commit(
                vec![AccountEvent::OrderFilled { trade }],
                CommandEntry::default(),
            )
            .unwrap();

        // The venue is the truth: balances become the snapshot; the fill
        // history stays — it is what the snapshot reconciles against.
        let snapshot = mirror(&[("USD", dec!(4_999.0)), ("BTC", dec!(0.1))]);
        let records = account.stamp(vec![AccountEvent::Reconciled(snapshot)]);
        account.append(&records).unwrap();

        let state = account.state().unwrap();
        assert_eq!(state.balances()["USD"], dec!(4_999.0));
        assert_eq!(state.filled_trades().len(), 1, "history survives");
    }

    #[test]
    fn reconciled_alone_never_initializes_an_account() {
        // Reconciliation refines an account; only Attached (or an epoch)
        // opens one.
        let dir = tempfile::tempdir().unwrap();
        let mut account = open(&dir);
        let snapshot = VenueSnapshot {
            complete: false,
            ..mirror(&[])
        };
        let records = account.stamp(vec![AccountEvent::Reconciled(snapshot)]);
        account.append(&records).unwrap();
        assert!(!account.is_initialized());
    }

    #[test]
    fn venue_snapshot_round_trips_digit_exact() {
        let snapshot = crate::spot::VenueSnapshot {
            balances: [("USD".to_string(), dec!(9999.983091586))]
                .into_iter()
                .collect(),
            complete: false,
            // An anchor carrying digit-exact rates: the nested money must ride
            // the wire as strings too, or a re-recorded rate loses precision.
            anchor: Some(crate::spot::WindowAnchor {
                equity: dec!(9999.983091586),
                currency: "USD".to_string(),
                fees: crate::spot::FeeRates::DEFAULT,
                slippage_rate: Rate::try_from(dec!(0.001)).unwrap(),
            }),
        };
        let record = AccountRecord::new(
            "2026-01-01T00:00:00Z".parse().unwrap(),
            Origin::Cli,
            AccountEvent::Attached(snapshot.clone()),
        );
        let json = serde_json::to_string(&record).unwrap();
        assert!(
            json.contains("\"9999.983091586\""),
            "money is a string on the wire: {json}"
        );
        assert!(
            json.contains(r#""maker_fee_rate":"0.0040""#) && json.contains("\"0.001\""),
            "anchor rates are strings on the wire: {json}"
        );
        let back: AccountRecord = serde_json::from_str(&json).unwrap();
        let AccountEvent::Attached(decoded) = back.event else {
            panic!("wrong event kind");
        };
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn record_round_trips_through_serde() {
        let dir = tempfile::tempdir().unwrap();
        let account = open(&dir);
        let mut state = PaperState::default();
        state.apply(&AccountEvent::Initialized(costless(dec!(10_000.0), "USD")));
        let trade = btc_buy(&state);
        for record in account.stamp(vec![
            AccountEvent::OrderFilled { trade },
            AccountEvent::OrderRejected(crate::spot::OrderRejection {
                side: OrderSide::Sell,
                pair: "BTCUSD".into(),
                volume: dec!(5.0),
                price: None,
                category: "validation".into(),
            }),
        ]) {
            let line = serde_json::to_string(&record).unwrap();
            assert!(!line.contains('\n'));
            let back: AccountRecord = serde_json::from_str(&line).unwrap();
            assert_eq!(
                serde_json::to_value(&back).unwrap(),
                serde_json::to_value(&record).unwrap()
            );
        }
    }

    /// A session marker's `session` stamp must survive the wire, and an
    /// unstamped entry must not serialize the key at all (old readers see no
    /// change).
    #[test]
    fn session_marker_command_entry_round_trips_and_stays_additive() {
        let marker = CommandEntry {
            name: "session start".into(),
            session: Some("s3".into()),
            ..CommandEntry::default()
        };
        let json = serde_json::to_string(&AccountEvent::Command(marker)).unwrap();
        assert!(
            json.contains("\"session\":\"s3\""),
            "marker carries its session: {json}"
        );
        let AccountEvent::Command(back) = serde_json::from_str(&json).unwrap() else {
            panic!("wrong event kind");
        };
        assert_eq!(back.session.as_deref(), Some("s3"));

        let plain = serde_json::to_string(&CommandEntry {
            name: "buy".into(),
            ..CommandEntry::default()
        })
        .unwrap();
        assert!(
            !plain.contains("\"session\""),
            "unstamped entries must not grow a key: {plain}"
        );
    }
}
