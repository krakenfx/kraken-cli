//! [`SpotPaper`] end to end over a temp journal and a fake quotes port.

use super::{
    AccountEvent, CommandEntry, CommandOutcome, Error, FillSource, Journal, OrderKind,
    OrderRequest, PaperOrderType, Placement, SpotPaper, SpotQuotes,
    account::{Origin, PaperAccount},
    fixtures::{command, costless, read_journal},
};
use crate::{OrderSide, Quote};
use kraken_types::{Symbol, TxId, VenuePair};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Debug, thiserror::Error)]
#[error("quotes down")]
struct QuotesDown;

/// A venue quoting a book the test moves; one switch takes it offline. A
/// clone is a handle on the same venue, kept by the test after the facade
/// takes its own.
#[derive(Clone, Default)]
struct FakeQuotes(Arc<Venue>);

#[derive(Default)]
struct Venue {
    book: Mutex<HashMap<Symbol, Quote>>,
    down: AtomicBool,
    asked: AtomicUsize,
}

impl FakeQuotes {
    fn quoting(pairs: &[(&str, Decimal, Decimal)]) -> Self {
        let fake = Self::default();
        for &(pair, ask, bid) in pairs {
            fake.set(pair, ask, bid);
        }
        fake
    }

    fn set(&self, pair: &str, ask: Decimal, bid: Decimal) {
        let symbol = Symbol::from_wire(pair).unwrap();
        self.0
            .book
            .lock()
            .unwrap()
            .insert(symbol, Quote { ask, bid });
    }

    fn go_offline(&self) {
        self.0.down.store(true, Ordering::SeqCst);
    }

    fn asked(&self) -> usize {
        self.0.asked.load(Ordering::SeqCst)
    }
}

impl SpotQuotes for FakeQuotes {
    type Error = QuotesDown;

    async fn quote(&self, pair: &VenuePair) -> Result<Quote, QuotesDown> {
        self.0.asked.fetch_add(1, Ordering::SeqCst);
        if self.0.down.load(Ordering::SeqCst) {
            return Err(QuotesDown);
        }
        let book = self.0.book.lock().unwrap();
        book.get(pair.symbol()).copied().ok_or(QuotesDown)
    }
}

/// A funded account with no fees or slippage, so every fill is the quote.
fn funded(dir: &Path, balance: Decimal, currency: &str) -> PathBuf {
    let path = dir.join("journal.jsonl");
    PaperAccount::open_at(path.clone(), Origin::Cli)
        .unwrap()
        .fund(costless(balance, currency))
        .unwrap();
    path
}

fn paper(path: &Path, quotes: FakeQuotes) -> SpotPaper<FakeQuotes> {
    SpotPaper::new(Journal::new(path.to_owned(), Origin::Cli), quotes)
}

fn order(side: OrderSide, pair: &str, volume: Decimal, price: Option<Decimal>) -> OrderRequest {
    OrderRequest {
        side,
        pair: pair.parse().unwrap(),
        volume,
        kind: price.map_or(OrderKind::Market, |price| OrderKind::Limit { price }),
    }
}

fn entry() -> CommandEntry {
    command("buy")
}

#[tokio::test]
async fn a_live_attachment_without_paper_fee_terms_cannot_simulate_a_trade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.jsonl");
    PaperAccount::open_at(path.clone(), Origin::Cli)
        .unwrap()
        .attach(super::fixtures::mirror(&[("USD", dec!(10_000))]))
        .unwrap();
    let quotes = FakeQuotes::quoting(&[("BTC/USD", dec!(100), dec!(100))]);
    let request = order(OrderSide::Buy, "BTC/USD", dec!(1), None);
    let paper = paper(&path, quotes.clone());
    assert!(matches!(
        paper.trade().place(entry(), &request).await,
        Err(Error::Paper(super::SpotError::MissingSimulationFees))
    ));
    assert_eq!(quotes.asked(), 0);
    assert_eq!(read_journal(&path).len(), 1);
}

#[tokio::test]
async fn retail_and_international_orders_settle_against_their_own_books() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[
        ("XBTUSD", dec!(120), dec!(119)),
        ("XBTUSD:BTNL", dec!(121), dec!(120)),
    ]);
    let paper = paper(&path, fake.clone());
    for pair in ["XBTUSD", "XBT/USD:BTNL"] {
        let limit = order(OrderSide::Buy, pair, dec!(1), Some(dec!(105)));
        paper.trade().place(entry(), &limit).await.unwrap();
    }
    fake.set("XBTUSD", dec!(100), dec!(99));
    let resting = paper
        .account()
        .orders(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert_eq!(resting.len(), 1);
    assert_eq!(resting[0].pair, "XBTUSD:BTNL");
    assert_eq!(resting[0].quote, "USD");
}

#[tokio::test]
async fn a_resting_order_fills_on_the_next_read_once_the_quote_crosses() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("ETH/USD", dec!(2001), dec!(2000))]);
    let paper = paper(&path, fake.clone());
    let limit = order(OrderSide::Buy, "ETHUSD", dec!(1), Some(dec!(1990)));
    paper.trade().place(entry(), &limit).await.unwrap();

    let resting = paper
        .account()
        .orders(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert_eq!(resting.len(), 1, "the ask is above the limit");

    fake.set("ETH/USD", dec!(1985), dec!(1984));
    let resting = paper
        .account()
        .orders(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert!(resting.is_empty(), "the ask crossed the limit");
    let history = paper
        .account()
        .history(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert_eq!(history.trades.len(), 1);
    assert_eq!(
        history.trades[0].price,
        dec!(1990),
        "a limit fills at its own price"
    );
}

/// A settle prices each order by its booked legs, asked in its own spelling:
/// `XRP/RLUSD` is kept as `XRPRLUSD`, which reads back as `XRPRL/USD`.
#[tokio::test]
async fn a_resting_order_fills_whatever_its_pair_is_spelled() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "RLUSD");
    let fake = FakeQuotes::quoting(&[("XRP/RLUSD", dec!(3), dec!(2.9))]);
    let paper = paper(&path, fake.clone());
    let limit = order(OrderSide::Buy, "XRP/RLUSD", dec!(10), Some(dec!(2.5)));
    paper.trade().place(entry(), &limit).await.unwrap();

    // The premise: the booked spelling no longer reads as the order's market.
    let spelled: VenuePair = "XRPRLUSD".parse().unwrap();
    assert_eq!(spelled.symbol().as_str(), "XRPRL/USD");
    // The settle asks in the spelling the order was booked under.
    fake.set("XRPRL/USD", dec!(2.4), dec!(2.3));
    let resting = paper
        .account()
        .orders(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert!(resting.is_empty(), "the crossing quote reached the order");
}

#[tokio::test]
async fn an_offline_venue_leaves_resting_orders_open_and_the_read_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("ETH/USD", dec!(2001), dec!(2000))]);
    let paper = paper(&path, fake.clone());
    let limit = order(OrderSide::Buy, "ETHUSD", dec!(1), Some(dec!(1990)));
    paper.trade().place(entry(), &limit).await.unwrap();

    fake.go_offline();
    let resting = paper
        .account()
        .orders(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert_eq!(resting.len(), 1);
}

/// Regression: a buy limit above the ask rested and filled at its own price
/// on the next command, paying 100 USD for 0.0001 BTC at an ask of 64,800.
#[tokio::test]
async fn a_limit_the_book_already_crosses_fills_on_placement_at_the_ask() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("BTC/USD", dec!(64_800), dec!(64_790))]);
    let paper = paper(&path, fake);
    let marketable = order(
        OrderSide::Buy,
        "BTCUSD",
        dec!(0.0001),
        Some(dec!(1_000_000)),
    );
    let placement = paper.trade().place(entry(), &marketable).await.unwrap();
    assert_eq!(placement.order_type(), PaperOrderType::Limit);
    let Placement::Filled { trade } = placement else {
        panic!("a limit above the ask takes it");
    };
    assert_eq!((trade.price, trade.cost), (dec!(64_800), dec!(6.48)));
    // No submission is journaled for it, so the fill itself must say limit.
    let journaled = read_journal(&path)
        .into_iter()
        .find_map(|record| match record.event {
            AccountEvent::OrderFilled { trade } => Some(trade),
            _ => None,
        })
        .unwrap();
    assert_eq!(journaled.order_type, Some(PaperOrderType::Limit));

    let state = PaperAccount::open_at(path, Origin::Cli)
        .unwrap()
        .into_state()
        .unwrap();
    assert!(state.open_orders().is_empty());
    assert_eq!(state.balance("USD"), dec!(9_993.52));
}

#[tokio::test]
async fn a_limit_placed_while_the_venue_cannot_quote_rests() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::default();
    fake.go_offline();
    let paper = paper(&path, fake);
    let limit = order(OrderSide::Buy, "BTCUSD", dec!(0.01), Some(dec!(45_000)));
    let placement = paper.trade().place(entry(), &limit).await.unwrap();
    assert!(matches!(placement, Placement::Limit { .. }));
}

#[tokio::test]
async fn a_market_order_fails_when_the_venue_cannot_quote_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::default();
    fake.go_offline();
    let paper = paper(&path, fake.clone());
    let err = paper
        .trade()
        .place(entry(), &order(OrderSide::Buy, "BTCUSD", dec!(0.01), None))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Venue(QuotesDown)), "{err}");
}

#[tokio::test]
async fn validate_decides_without_settling_or_committing() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("BTC/USD", dec!(50_000), dec!(49_900))]);
    let paper = paper(&path, fake.clone());
    // A resting order a settle would fill: validate must leave it resting.
    let resting = order(OrderSide::Buy, "BTCUSD", dec!(0.01), Some(dec!(45_000)));
    paper.trade().place(entry(), &resting).await.unwrap();
    fake.set("BTC/USD", dec!(44_000), dec!(43_900));
    let before = read_journal(&path).len();
    let asked = fake.asked();

    let affordable = order(OrderSide::Buy, "BTCUSD", dec!(0.1), None);
    paper.trade().validate(&affordable).await.unwrap();
    let too_big = order(OrderSide::Buy, "BTCUSD", dec!(1), None);
    let err = paper.trade().validate(&too_big).await.unwrap_err();
    assert!(
        err.to_string().starts_with("Insufficient USD balance"),
        "{err}"
    );

    assert_eq!(
        read_journal(&path).len(),
        before,
        "validate wrote to the journal"
    );
    assert_eq!(
        fake.asked() - asked,
        2,
        "one quote per market order, no settle"
    );
}

#[tokio::test]
async fn cancel_all_releases_every_resting_order_in_one_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[
        ("ETH/USD", dec!(2001), dec!(2000)),
        ("BTC/USD", dec!(50_000), dec!(49_900)),
    ]);
    let paper = paper(&path, fake);
    let mut placed = HashSet::new();
    for request in [
        order(OrderSide::Buy, "ETHUSD", dec!(1), Some(dec!(1990))),
        order(OrderSide::Buy, "BTCUSD", dec!(0.01), Some(dec!(45_000))),
    ] {
        let Placement::Limit { order } = paper.trade().place(entry(), &request).await.unwrap()
        else {
            panic!("a limit below the ask rests");
        };
        placed.insert(order.id);
    }

    let cancelled = paper
        .trade()
        .cancel_all(command("cancel_all"))
        .await
        .unwrap();
    let ids: HashSet<_> = cancelled.into_iter().map(|o| o.id).collect();
    assert_eq!(ids, placed);
    let resting = paper
        .account()
        .orders(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert!(resting.is_empty());

    let account = PaperAccount::open_at(path, Origin::Cli).unwrap();
    let state = account.state().unwrap();
    assert_eq!(
        state.reserved("USD"),
        Decimal::ZERO,
        "funds stayed reserved"
    );
    assert_eq!(state.available_balance("USD"), dec!(10_000));
}

/// The audit is a second transaction: under another writer's lock it is
/// dropped, never blocked on and never written past the lock.
#[test]
fn a_failure_audit_under_a_held_lock_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let before = read_journal(&path).len();

    let held = PaperAccount::open_at(path.clone(), Origin::Cli).unwrap();
    Journal::new(path.clone(), Origin::Cli).record_failure(entry(), "validation");
    drop(held);

    assert_eq!(read_journal(&path).len(), before);
}

#[tokio::test]
async fn a_venue_ledger_read_never_settles() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("ETH/USD", dec!(2001), dec!(2000))]);
    let paper = paper(&path, fake.clone());
    let limit = order(OrderSide::Buy, "ETHUSD", dec!(1), Some(dec!(1990)));
    paper.trade().place(entry(), &limit).await.unwrap();
    fake.set("ETH/USD", dec!(1985), dec!(1984));

    let asked = fake.asked();
    let resting = paper
        .account()
        .orders(entry(), FillSource::Venue)
        .await
        .unwrap();
    assert_eq!(
        resting.len(),
        1,
        "a live ledger's fills come from the venue"
    );
    assert_eq!(fake.asked(), asked);
}

/// A BTC account that sold BTC holds USD, and the venue lists BTC/USD, not
/// USD/BTC: the holding is marked by inverting the listed market's ask.
#[tokio::test]
async fn a_holding_listed_the_other_way_round_is_marked_by_the_inverse() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(1), "BTC");
    let fake = FakeQuotes::quoting(&[("BTC/USD", dec!(50_000), dec!(49_000))]);
    let paper = paper(&path, fake.clone());
    let sell = order(OrderSide::Sell, "BTC/USD", dec!(0.5), None);
    paper.trade().place(entry(), &sell).await.unwrap();

    let status = paper
        .account()
        .status(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert!(status.valuation.is_complete());
    // 0.5 BTC held, plus 24 500 USD at 1/50 000 BTC each.
    assert_eq!(status.valuation.value, dec!(0.99));
    assert_eq!(status.pnl.amount, dec!(-0.01));
    assert_eq!(status.pnl.pct, dec!(-1));
}

#[tokio::test]
async fn a_holding_nobody_quotes_is_reported_unmarked_not_valued_at_zero() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("BTC/USD", dec!(50_000), dec!(49_000))]);
    let paper = paper(&path, fake.clone());
    let buy = order(OrderSide::Buy, "BTCUSD", dec!(0.1), None);
    paper.trade().place(entry(), &buy).await.unwrap();
    fake.go_offline();

    let status = paper
        .account()
        .status(entry(), FillSource::Simulated)
        .await
        .unwrap();
    assert!(!status.valuation.is_complete());
    assert!(status.valuation.unmarked.contains("BTC"));
    assert_eq!(status.valuation.value, dec!(5_000), "cash is still counted");
}

#[test]
fn a_failed_order_leaves_its_rejection_and_the_command_on_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let journal = Journal::new(path.clone(), Origin::Cli);
    journal.record_failure(
        CommandEntry {
            name: "buy".into(),
            pair: Some("BTCUSD".into()),
            side: Some(OrderSide::Buy),
            volume: Some(dec!(1)),
            ..CommandEntry::default()
        },
        "validation",
    );
    journal.record_failure(
        CommandEntry {
            name: "cancel".into(),
            order_id: Some(TxId::new("PAPER-00009").to_string()),
            ..CommandEntry::default()
        },
        "validation",
    );

    let events: Vec<AccountEvent> = read_journal(&path)
        .into_iter()
        .skip(1)
        .map(|r| r.event)
        .collect();
    assert_eq!(
        events.len(),
        3,
        "a rejection for the order, none for the cancel"
    );
    match &events[0] {
        AccountEvent::OrderRejected(rejection) => {
            assert_eq!(rejection.pair, "BTCUSD");
            assert_eq!(rejection.category, "validation");
        }
        other => panic!("expected the rejection first, got {other:?}"),
    }
    for event in &events[1..] {
        let AccountEvent::Command(entry) = event else {
            panic!("expected a command entry, got {event:?}");
        };
        assert!(
            matches!(&entry.outcome, CommandOutcome::Err { category } if category == "validation")
        );
    }
}

#[tokio::test]
async fn a_placed_market_order_records_its_outcome_and_fills_at_the_ask() {
    let dir = tempfile::tempdir().unwrap();
    let path = funded(dir.path(), dec!(10_000), "USD");
    let fake = FakeQuotes::quoting(&[("BTC/USD", dec!(50_000), dec!(49_900))]);
    let paper = paper(&path, fake.clone());
    let placement = paper
        .trade()
        .place(entry(), &order(OrderSide::Buy, "XBTUSD", dec!(0.1), None))
        .await
        .unwrap();
    assert_eq!(placement.order_type(), PaperOrderType::Market);
    let Placement::Filled { trade } = placement else {
        panic!("a market order fills");
    };
    assert_eq!((trade.price, trade.pair.as_str()), (dec!(50_000), "XBTUSD"));

    let last = read_journal(&path).pop().unwrap();
    let AccountEvent::Command(entry) = last.event else {
        panic!("the commit ends with its command entry");
    };
    assert!(
        matches!(entry.outcome, CommandOutcome::Ok { ref trade_ids, .. } if trade_ids == std::slice::from_ref(&trade.id))
    );
}
