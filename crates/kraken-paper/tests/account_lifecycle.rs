//! The full journal lifecycle driven through the public API only — the
//! boundary proof: if this flow cannot be written against `pub` items, the
//! next crate up cannot write it either.

#![allow(clippy::unwrap_used)]

use chrono::Utc;
use kraken_paper::{
    OrderSide, Quote,
    spot::{
        AccountEvent, CommandEntry, DEFAULT_SLIPPAGE_RATE, FeeRates, FillSource, PaperConfig,
        SpotError,
        account::{AccountRecord, Origin, PaperAccount},
    },
};
use rust_decimal_macros::dec;
use std::path::Path;

fn config(balance: rust_decimal::Decimal) -> PaperConfig {
    PaperConfig {
        balance,
        currency: "USD".into(),
        fees: FeeRates::DEFAULT,
        slippage_rate: DEFAULT_SLIPPAGE_RATE,
    }
}

fn entry(name: &str) -> CommandEntry {
    CommandEntry {
        name: name.into(),
        ..CommandEntry::default()
    }
}

fn funded(path: &Path) -> PaperAccount {
    let mut account = PaperAccount::open_at(path.to_owned(), Origin::Cli).unwrap();
    assert!(!account.is_initialized());
    account.fund(config(dec!(10_000))).unwrap();
    account
}

fn events(path: &Path) -> Vec<AccountEvent> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<AccountRecord>(line).unwrap().event)
        .collect()
}

/// Journal-is-the-source-of-truth: a lived sequence of fund, market fill,
/// limit submit, and cancel folds back — on a fresh open — into exactly the
/// live state the commands built.
#[test]
fn replayed_journal_equals_the_lived_account() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let mut account = funded(&path);
    let pair = "BTCUSD".parse().unwrap();

    let book = Quote {
        ask: dec!(50_000),
        bid: dec!(49_900),
    };
    let trade = account
        .state()
        .unwrap()
        .decide_market_order(OrderSide::Buy, &pair, dec!(0.1), book, Utc::now())
        .unwrap();
    account
        .commit(vec![AccountEvent::OrderFilled { trade }], entry("buy"))
        .unwrap();

    let order = account
        .state()
        .unwrap()
        .decide_limit_order(OrderSide::Sell, &pair, dec!(0.05), dec!(60_000), Utc::now())
        .unwrap();
    let order_id = order.id.clone();
    account
        .commit(vec![AccountEvent::OrderSubmitted { order }], entry("sell"))
        .unwrap();

    let cancelled = account.state().unwrap().decide_cancel(&order_id).unwrap();
    account
        .commit(
            vec![AccountEvent::OrderCancelled { order: cancelled }],
            entry("cancel"),
        )
        .unwrap();

    let live = account.state().unwrap().clone();
    drop(account); // release the writer lock for the fresh open

    let reopened = PaperAccount::open_at(path, Origin::Cli).unwrap();
    let folded = reopened.state().unwrap();
    assert_eq!(folded, &live);
    assert_eq!(folded.filled_trades().len(), 1);
    assert_eq!(folded.cancelled_orders().len(), 1);
    assert!(folded.open_orders().is_empty());
}

/// Funding is the one first epoch; a reset and a promotion each start a new
/// one on the record, the promotion behind its fill-source divide.
#[test]
fn an_account_is_funded_once_then_reset_and_promoted_on_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let mut account = funded(&path);
    let err = account.fund(config(dec!(1))).unwrap_err();
    assert!(matches!(err, SpotError::AlreadyInitialized), "{err}");

    account
        .reset(config(dec!(5_000)), "workspace reset")
        .unwrap();
    assert_eq!(account.state().unwrap().starting_balance(), dec!(5_000));
    account
        .promote(config(dec!(2_000)), "workspace promote")
        .unwrap();
    assert_eq!(account.state().unwrap().balance("USD"), dec!(2_000));
    drop(account);

    let kinds: Vec<String> = events(&path)
        .iter()
        .map(|event| match event {
            AccountEvent::Command(entry) => format!("command:{}", entry.name),
            AccountEvent::FillSourceChanged { from, to } => format!("{from:?}->{to:?}"),
            other => format!("{other:?}")
                .split('(')
                .next()
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "Initialized",
            "Reset",
            "command:workspace reset",
            &format!("{:?}->{:?}", FillSource::Simulated, FillSource::Venue),
            "Reset",
            "command:workspace promote",
        ]
    );
}

/// A journal written by a newer build refuses the whole handle at open, as
/// `Incompatible` — visible to an external consumer as its own variant.
#[test]
fn newer_version_record_is_refused_as_incompatible() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"v":99,"ts":"2026-01-01T00:00:00Z","origin":"cli","event":"initialized","balance":"500.0","currency":"USD","fee_rate":"0.0","slippage_rate":"0.0"}"#,
            "\n"
        ),
    )
    .unwrap();
    let err = match PaperAccount::open_at(path, Origin::Cli) {
        Ok(_) => panic!("newer journal must be refused at open"),
        Err(e) => e,
    };
    assert!(matches!(err, SpotError::NewerJournal { .. }), "got: {err}");
}

/// Observational audit entries land on the record but never change the fold,
/// across a reload.
#[test]
fn audit_entries_round_trip_without_changing_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let mut account = funded(&path);
    let before = account.state().unwrap().clone();

    account.audit(&account.stamp(vec![AccountEvent::Command(entry("status"))]));
    drop(account);

    let reopened = PaperAccount::open_at(path, Origin::Cli).unwrap();
    assert_eq!(reopened.state().unwrap(), &before);
}
