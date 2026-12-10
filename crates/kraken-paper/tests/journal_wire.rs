//! A spot journal written by 0.5.1 is the persisted contract: every record
//! must read back, re-serialize unchanged bar an epoch's one `fee_rate` (now
//! equal maker and taker rates), and fold.

use kraken_paper::{
    Rate,
    spot::{
        AccountEvent, FeeRates,
        account::{AccountRecord, Origin, PaperAccount},
    },
};
use rust_decimal_macros::dec;

const JOURNAL_0_5_1: &str = include_str!("fixtures/spot_journal_0_5_1.jsonl");

/// State-changing records are byte-exact. A command entry's `balances` is a
/// hash map whose key order was never stable, so it compares as JSON.
#[test]
fn a_0_5_1_journal_re_serializes_unchanged() {
    for (line_no, line) in JOURNAL_0_5_1.lines().enumerate() {
        let line_no = line_no + 1;
        let record: AccountRecord =
            serde_json::from_str(line).unwrap_or_else(|err| panic!("line {line_no}: {err}"));
        let written = serde_json::to_string(&record).unwrap();
        if matches!(record.event, AccountEvent::Command(_)) {
            let parse = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
            assert_eq!(parse(&written), parse(line), "line {line_no} drifted");
        } else {
            assert_eq!(written, as_two_rates(line), "line {line_no} drifted");
        }
    }
}

/// An `initialized` or `reset` line as this build writes it.
fn as_two_rates(line: &str) -> String {
    let Some((before, after)) = line.split_once(r#""fee_rate":""#) else {
        return line.to_owned();
    };
    let Some((rate, rest)) = after.split_once('"') else {
        return line.to_owned();
    };
    format!(r#"{before}"maker_fee_rate":"{rate}","taker_fee_rate":"{rate}"{rest}"#)
}

/// The records before the reset, folded on their own: an upgrade without a
/// reset must book every 0.5.1 fill and cancel as 0.5.1 did.
#[test]
fn a_0_5_1_journal_before_its_reset_folds_to_the_0_5_1_balances() {
    let before_reset: String = JOURNAL_0_5_1
        .lines()
        .take_while(|line| !line.contains(r#""event":"reset""#))
        .map(|line| format!("{line}\n"))
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.jsonl");
    std::fs::write(&path, before_reset).unwrap();

    let account = PaperAccount::open_at(path, Origin::Cli).unwrap();
    let state = account.state().unwrap();
    // The last 0.5.1 audit before the reset recorded these balances.
    let balances = state.balances();
    assert_eq!(balances["USD"], dec!(7580.682511714));
    assert_eq!(balances["BTC"], dec!(0.006));
    assert_eq!(balances["ETH"], dec!(1));
    let rate = Rate::try_from(dec!(0.0026)).unwrap();
    assert_eq!(
        state.fees(),
        FeeRates::flat(rate),
        "one 0.5.1 rate, both roles"
    );
    assert_eq!(state.filled_trades().len(), 4);
    assert_eq!(state.cancelled_orders().len(), 2);
    assert!(state.open_orders().is_empty());
}

#[test]
fn a_0_5_1_journal_folds_into_its_account() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.jsonl");
    std::fs::write(&path, JOURNAL_0_5_1).unwrap();
    let account = PaperAccount::open_at(path, Origin::Cli).unwrap();
    let state = account.state().unwrap();
    assert_eq!(state.starting_balance(), dec!(5000));
    assert!(state.open_orders().is_empty());
    assert!(
        state.filled_trades().is_empty(),
        "the reset opened a new epoch"
    );
}
