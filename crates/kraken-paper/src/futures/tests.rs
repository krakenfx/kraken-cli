//! The facade end to end, against a fake feed and a temp state file.

use super::{
    Error, FuturesError, FuturesPaper, StateFile,
    account::{AccountTerms, TermsUpdate},
    market::{BookLevel, MarketFeed, OrderBook, Ticker},
    trade::{BatchOutcome, OrderRequest, OrderType},
    types::{Leverage, Perpetual},
};
use crate::OrderSide;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::{
    collections::{BTreeSet, HashMap},
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Debug, thiserror::Error)]
#[error("feed down")]
struct FeedDown;

/// Answers from fixed tables, counting every call; `down` fails them all.
#[derive(Debug, Default)]
struct FakeFeed {
    listed: BTreeSet<Perpetual>,
    tickers: HashMap<Perpetual, Ticker>,
    books: HashMap<Perpetual, OrderBook>,
    funding: HashMap<Perpetual, Decimal>,
    down: bool,
    calls: AtomicUsize,
}

impl FakeFeed {
    fn listing(symbols: &[Perpetual]) -> Self {
        Self {
            listed: symbols.iter().cloned().collect(),
            ..Self::default()
        }
    }

    fn quoting(mut self, symbol: &Perpetual, bid: Decimal, ask: Decimal) -> Self {
        let mid = (bid + ask) / dec!(2);
        self.tickers.insert(
            symbol.clone(),
            Ticker {
                bid: Some(bid),
                ask: Some(ask),
                last: Some(mid),
                mark: mid,
                index: mid,
            },
        );
        self
    }

    fn down() -> Self {
        Self {
            down: true,
            ..Self::default()
        }
    }

    fn answer(&self) -> Result<(), FeedDown> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.down { Err(FeedDown) } else { Ok(()) }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl MarketFeed for FakeFeed {
    type Error = FeedDown;

    async fn perpetuals(&self) -> Result<BTreeSet<Perpetual>, FeedDown> {
        self.answer()?;
        Ok(self.listed.clone())
    }

    async fn ticker(&self, symbol: &Perpetual) -> Result<Ticker, FeedDown> {
        self.answer()?;
        self.tickers.get(symbol).cloned().ok_or(FeedDown)
    }

    async fn order_book(&self, symbol: &Perpetual) -> Result<OrderBook, FeedDown> {
        self.answer()?;
        self.books.get(symbol).cloned().ok_or(FeedDown)
    }

    async fn funding_rate(&self, symbol: &Perpetual) -> Result<Decimal, FeedDown> {
        self.answer()?;
        self.funding.get(symbol).copied().ok_or(FeedDown)
    }
}

fn xbt() -> Perpetual {
    "PF_XBTUSD".parse().unwrap()
}

fn eth() -> Perpetual {
    "PF_ETHUSD".parse().unwrap()
}

fn store_in(dir: &tempfile::TempDir) -> StateFile {
    StateFile::new(dir.path().join("paper").join("futures_state.json"))
}

/// A freshly initialized account on `dir`, reached through `feed`.
fn paper(dir: &tempfile::TempDir, feed: FakeFeed) -> FuturesPaper<FakeFeed> {
    let store = store_in(dir);
    if !store.path().exists() {
        store
            .init(&AccountTerms::with_fee_rate(crate::Rate::ZERO))
            .unwrap();
    }
    FuturesPaper::new(store, feed)
}

fn order(side: OrderSide, symbol: Perpetual, order_type: OrderType, size: Decimal) -> OrderRequest {
    OrderRequest {
        leverage: Some(Leverage::try_from(dec!(10)).unwrap()),
        ..OrderRequest::new(side, symbol, order_type, size)
    }
}

fn market_buy(symbol: Perpetual) -> OrderRequest {
    order(OrderSide::Buy, symbol, OrderType::Market, dec!(0.1))
}

fn limit(side: OrderSide, symbol: Perpetual, price: Decimal) -> OrderRequest {
    OrderRequest {
        price: Some(price),
        ..order(side, symbol, OrderType::Limit, dec!(0.1))
    }
}

#[tokio::test]
async fn an_order_fills_against_the_feed_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let live = || FakeFeed::listing(&[xbt()]).quoting(&xbt(), dec!(49900), dec!(50000));
    let placed = paper(&dir, live())
        .trade()
        .order(market_buy(xbt()))
        .await
        .unwrap();
    assert_eq!(placed.fills[0].price, dec!(50000), "a buy takes the ask");

    let reopened = paper(&dir, live());
    let positions = reopened.account().positions().await.unwrap();
    assert_eq!(positions.positions.len(), 1);
    assert_eq!(reopened.account().fills().unwrap().len(), 1);
}

#[tokio::test]
async fn a_batched_trailing_stop_fills_on_a_reversal_from_its_market_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let feed_at = |bid, ask| FakeFeed::listing(&[xbt()]).quoting(&xbt(), bid, ask);
    let initial = paper(&dir, feed_at(dec!(49900), dec!(50100)));
    let row = OrderRequest {
        trailing_stop_max_deviation: Some(dec!(2)),
        ..order(OrderSide::Buy, xbt(), OrderType::TrailingStop, dec!(0.1))
    };
    let placements = initial.trade().order_batch(vec![row]).await.unwrap();
    let BatchOutcome::Placed(id) = &placements[0].outcome else {
        panic!("expected the trailing stop to rest: {placements:?}");
    };
    // Listing, ticker, and book suffice even when there are no marks at
    // reconciliation.
    assert_eq!(initial.feed().calls(), 3);
    assert_eq!(
        initial.account().order(id).unwrap().trailing_anchor,
        Some(dec!(50000))
    );

    let favorable = paper(&dir, feed_at(dec!(47900), dec!(48100)));
    assert_eq!(favorable.account().balance().await.unwrap().open_orders, 1);
    assert_eq!(
        favorable.account().order(id).unwrap().trailing_anchor,
        Some(dec!(48000))
    );

    let reversal = paper(&dir, feed_at(dec!(48860), dec!(49060)));
    assert_eq!(reversal.account().balance().await.unwrap().open_orders, 0);
    let fills = reversal.account().fills().unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(&fills[0].order_id, id);
    assert_eq!(fills[0].price, dec!(48960));
}

#[tokio::test]
async fn an_unlisted_symbol_is_refused_before_the_account_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(&dir, FakeFeed::listing(&[eth()]));
    let err = paper.trade().order(market_buy(xbt())).await.unwrap_err();
    assert!(matches!(err, Error::Paper(FuturesError::NotListed(s)) if s == xbt()));
}

#[tokio::test]
async fn a_dead_feed_reaches_an_order_as_a_feed_error() {
    let dir = tempfile::tempdir().unwrap();
    let err = paper(&dir, FakeFeed::down())
        .trade()
        .order(market_buy(xbt()))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Venue(FeedDown)));
}

#[tokio::test]
async fn an_unpriced_quote_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(
        &dir,
        FakeFeed::listing(&[xbt()]).quoting(&xbt(), Decimal::ZERO, Decimal::ZERO),
    );
    let err = paper.trade().order(market_buy(xbt())).await.unwrap_err();
    assert!(matches!(err, Error::Paper(FuturesError::UnpricedQuote(_))));
}

#[tokio::test]
async fn reads_survive_a_dead_feed_by_naming_what_they_could_not_price() {
    let dir = tempfile::tempdir().unwrap();
    paper(
        &dir,
        FakeFeed::listing(&[xbt()]).quoting(&xbt(), dec!(49900), dec!(50000)),
    )
    .trade()
    .order(limit(OrderSide::Buy, xbt(), dec!(40000)))
    .await
    .unwrap();

    let balance = paper(&dir, FakeFeed::down())
        .account()
        .balance()
        .await
        .unwrap();
    assert_eq!(balance.open_orders, 1);
    assert_eq!(balance.freshness.unpriced_symbols, [xbt()]);
    assert_eq!(
        balance.freshness.last_reconciled_at, None,
        "nothing was checked, so nothing is stamped"
    );
}

#[tokio::test]
async fn an_unpriced_symbol_keeps_the_last_reconcile_stamp() {
    let dir = tempfile::tempdir().unwrap();
    let both = || FakeFeed::listing(&[xbt(), eth()]).quoting(&xbt(), dec!(49900), dec!(50000));
    let paper = paper(&dir, both().quoting(&eth(), dec!(2990), dec!(3000)));
    paper.trade().order(market_buy(xbt())).await.unwrap();
    paper.trade().order(market_buy(eth())).await.unwrap();
    let stamped = paper
        .account()
        .balance()
        .await
        .unwrap()
        .freshness
        .last_reconciled_at;
    assert!(stamped.is_some());

    // ETH's ticker stops answering; XBT still prices.
    let positions = super::FuturesPaper::new(store_in(&dir), both())
        .account()
        .positions()
        .await
        .unwrap();
    assert_eq!(positions.freshness.unpriced_symbols, [eth()]);
    assert_eq!(positions.freshness.last_reconciled_at, stamped);
    let by_symbol = |s: &Perpetual| {
        positions
            .positions
            .iter()
            .find(|v| &v.position.symbol == s)
            .unwrap()
    };
    assert_eq!(by_symbol(&eth()).mark_price, None);
    assert_eq!(by_symbol(&eth()).unrealized_pnl(), None);
    assert!(by_symbol(&xbt()).mark_price.is_some());
}

#[tokio::test]
async fn a_reconcile_is_kept_when_the_order_after_it_fails() {
    let dir = tempfile::tempdir().unwrap();
    let both = || FakeFeed::listing(&[xbt(), eth()]).quoting(&eth(), dec!(2990), dec!(3000));
    paper(&dir, both())
        .trade()
        .order(limit(OrderSide::Buy, eth(), dec!(2900)))
        .await
        .unwrap();

    // ETH now trades through the resting buy; XBT has no ticker at all.
    let crossed = both().quoting(&eth(), dec!(2800), dec!(2810));
    let paper = paper(&dir, crossed);
    let err = paper.trade().order(market_buy(xbt())).await.unwrap_err();
    assert!(matches!(err, Error::Venue(FeedDown)));
    assert_eq!(
        paper.account().fills().unwrap().len(),
        1,
        "the ETH limit filled"
    );
}

#[tokio::test]
async fn an_amend_reconciles_first_and_is_refused_margin_the_loss_used() {
    let dir = tempfile::tempdir().unwrap();
    let at = |xbt_mid: Decimal| {
        FakeFeed::listing(&[xbt(), eth()])
            .quoting(&xbt(), xbt_mid - dec!(10), xbt_mid + dec!(10))
            .quoting(&eth(), dec!(1999), dec!(2001))
    };
    let paper = paper(&dir, at(dec!(50000)));
    paper
        .trade()
        .order(order(
            OrderSide::Buy,
            xbt(),
            OrderType::Market,
            Decimal::ONE,
        ))
        .await
        .unwrap();
    let resting = paper
        .trade()
        .order(limit(OrderSide::Buy, eth(), dec!(1500)))
        .await
        .unwrap();

    // XBT is 3000 below entry now: at entry the bigger order would fit.
    let amended = super::FuturesPaper::new(store_in(&dir), at(dec!(47000)))
        .trade()
        .order_amend(super::trade::OrderAmendRequest {
            order_id: resting.order_id,
            size: Some(dec!(20)),
            price: None,
            stop_price: None,
        })
        .await;
    assert!(
        matches!(
            amended,
            Err(Error::Paper(FuturesError::InsufficientMargin { .. }))
        ),
        "{amended:?}"
    );
}

#[tokio::test]
async fn a_post_only_reprice_whose_ticker_fails_returns_the_feed_error() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(
        &dir,
        FakeFeed::listing(&[xbt()]).quoting(&xbt(), dec!(49900), dec!(50100)),
    );
    let resting = paper
        .trade()
        .order(OrderRequest {
            price: Some(dec!(49000)),
            ..order(OrderSide::Buy, xbt(), OrderType::Post, dec!(0.1))
        })
        .await
        .unwrap();

    // The ticker stops answering: a retry may work, so it is not a refusal.
    let amended = super::FuturesPaper::new(store_in(&dir), FakeFeed::listing(&[xbt()]))
        .trade()
        .order_amend(super::trade::OrderAmendRequest {
            order_id: resting.order_id,
            size: None,
            price: Some(dec!(49100)),
            stop_price: None,
        })
        .await;
    assert!(
        matches!(amended, Err(Error::Venue(FeedDown))),
        "{amended:?}"
    );
}

#[tokio::test]
async fn an_ioc_sell_walks_a_book_the_venue_lists_worst_bid_first() {
    // Kraken's futures REST lists bids ascending: [1, …] first, best last.
    let level = |price, size| BookLevel { price, size };
    let mut feed = FakeFeed::listing(&[xbt()]).quoting(&xbt(), dec!(49900), dec!(50000));
    feed.books.insert(
        xbt(),
        OrderBook {
            asks: vec![level(dec!(50000), dec!(5)), level(dec!(50100), dec!(5))],
            bids: vec![
                level(dec!(1), dec!(5)),
                level(dec!(49800), dec!(5)),
                level(dec!(49900), dec!(5)),
            ],
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(&dir, feed);
    let sell = OrderRequest {
        price: Some(dec!(49650)),
        ..order(OrderSide::Sell, xbt(), OrderType::Ioc, dec!(0.1))
    };
    let placed = paper.trade().order(sell).await.unwrap();
    assert_eq!(
        placed.status,
        super::OrderStatus::Filled,
        "{:?}",
        placed.message
    );
}

#[tokio::test]
async fn a_batch_fok_without_depth_is_reported_as_not_placed() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(
        &dir,
        FakeFeed::listing(&[xbt()]).quoting(&xbt(), dec!(49900), dec!(50000)),
    );
    let fok = OrderRequest {
        price: Some(dec!(50500)),
        ..order(OrderSide::Buy, xbt(), OrderType::Fok, dec!(0.1))
    };
    let results = paper.trade().order_batch(vec![fok]).await.unwrap();
    assert!(
        matches!(
            &results[0].outcome,
            BatchOutcome::Unfilled {
                status: super::OrderStatus::Rejected,
                ..
            }
        ),
        "{:?}",
        results[0].outcome
    );
}

#[tokio::test]
async fn batch_rows_fail_alone() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(
        &dir,
        FakeFeed::listing(&[xbt(), eth()]).quoting(&xbt(), dec!(49900), dec!(50000)),
    );
    let too_big = order(OrderSide::Buy, xbt(), OrderType::Market, dec!(1000));
    let results = paper
        .trade()
        .order_batch(vec![market_buy(xbt()), market_buy(eth()), too_big])
        .await
        .unwrap();
    assert!(matches!(results[0].outcome, BatchOutcome::Placed(_)));
    assert!(matches!(results[1].outcome, BatchOutcome::NoMarketData));
    assert!(matches!(
        results[2].outcome,
        BatchOutcome::Rejected(FuturesError::InsufficientMargin { .. })
    ));
}

#[test]
fn offline_calls_never_touch_the_feed() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(&dir, FakeFeed::listing(&[xbt()]));
    let trade = paper.trade();
    let account = paper.account();
    trade
        .set_leverage(xbt(), Leverage::try_from(dec!(5)).unwrap())
        .unwrap();
    assert!(trade.cancel_all(None).unwrap().is_empty());
    assert!(account.open_orders().unwrap().is_empty());
    assert!(account.fills().unwrap().is_empty());
    assert!(account.history().unwrap().is_empty());
    assert_eq!(account.leverage(Some("pf_xbtusd")).unwrap().len(), 1);
    store_in(&dir).reset(TermsUpdate::default()).unwrap();
    assert_eq!(paper.feed().calls(), 0);
}

#[test]
fn init_refuses_an_existing_account() {
    let dir = tempfile::tempdir().unwrap();
    paper(&dir, FakeFeed::default());
    assert!(matches!(
        store_in(&dir).init(&AccountTerms::with_fee_rate(crate::Rate::ZERO)),
        Err(FuturesError::AlreadyInitialized)
    ));
}

#[test]
fn reset_recovers_a_state_file_this_build_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(&dir, FakeFeed::default());
    let store = store_in(&dir);
    let damaged = r#"{"balance": "lost"}"#;
    std::fs::write(store.path(), damaged).unwrap();
    assert!(matches!(
        paper.account().open_orders(),
        Err(FuturesError::Unreadable(_))
    ));

    assert!(matches!(
        store.reset(TermsUpdate::default()),
        Err(FuturesError::Unreadable(_))
    ));
    assert_eq!(std::fs::read_to_string(store.path()).unwrap(), damaged);

    let rate = crate::Rate::try_from(dec!(0.001)).unwrap();
    let terms = store
        .reset(TermsUpdate {
            collateral: Some(dec!(500)),
            fee_rate: Some(rate),
            ..TermsUpdate::default()
        })
        .unwrap();
    assert_eq!(terms.collateral(), dec!(500));
    assert_eq!(terms.fee_rate(), rate);
    assert!(paper.account().open_orders().unwrap().is_empty());
}

#[test]
fn reset_replaces_a_stored_collateral_this_build_would_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store
        .init(&AccountTerms::with_fee_rate(crate::Rate::ZERO))
        .unwrap();
    let mut account = store.load().unwrap();
    // 0.4 and 0.5 accepted any positive balance at init.
    account.starting_collateral = crate::MAX_MONEY * dec!(5);
    store.save(&account).unwrap();

    let terms = store_in(&dir)
        .reset(TermsUpdate {
            collateral: Some(dec!(500)),
            ..TermsUpdate::default()
        })
        .unwrap();
    assert_eq!(terms.collateral(), dec!(500));
}

#[test]
fn a_second_writer_is_refused_not_queued() {
    let dir = tempfile::tempdir().unwrap();
    let paper = paper(&dir, FakeFeed::default());
    let _held = store_in(&dir).lock().unwrap();
    assert!(matches!(
        paper.trade().cancel_all(None),
        Err(FuturesError::Store(_))
    ));
}
