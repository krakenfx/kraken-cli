use super::{pricing::executable_depth, reconcile::Reconciliation, *};
use crate::{
    MAX_MONEY, MoneyError,
    futures::{
        FuturesError,
        account::{AccountTerms, TermsUpdate},
        market::{BookLevel, Market, Marks, OrderBook, Ticker},
        trade::{
            BatchOutcome, CancelRequest, DeviationUnit, OrderAmendRequest, OrderRequest, OrderType,
            PriceField, TriggerSignal,
        },
        types::{ClientOrderId, Leverage, OrderId, Perpetual, PositionSide},
    },
};
use chrono::{Duration, Utc};
use kraken_core::OrderSide::{self, Buy, Sell};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::HashMap;

const TEST_FEE_RATE: crate::Rate = crate::Rate::from_const(dec!(0.0005));

/// With no reconcile marks positions count at entry, as when the feed is down.
impl MarginAccount {
    fn place_unmarked(
        &mut self,
        req: OrderRequest,
        quote: &Market,
    ) -> crate::futures::Result<crate::futures::trade::OrderPlacement> {
        self.place_order(req, quote, &Marks::default())
    }

    fn amend_unmarked(&mut self, req: OrderAmendRequest) -> crate::futures::Result<Order> {
        self.amend_order(req, None, &Marks::default())
    }
}

fn xbt() -> Perpetual {
    "PF_XBTUSD".parse().unwrap()
}

fn eth() -> Perpetual {
    "PF_ETHUSD".parse().unwrap()
}

fn lev(x: Decimal) -> Leverage {
    Leverage::try_from(x).unwrap()
}

fn account_with(collateral: Decimal) -> MarginAccount {
    MarginAccount::new(&AccountTerms::new(collateral, "USD", TEST_FEE_RATE).unwrap())
}

fn test_state() -> MarginAccount {
    account_with(dec!(10000))
}

/// An account that prefers 10x on PF_XBTUSD.
fn with_xbt_preference(mut s: MarginAccount) -> MarginAccount {
    s.set_leverage(xbt(), lev(dec!(10)));
    s
}

fn level(price: Decimal, size: Decimal) -> BookLevel {
    BookLevel { price, size }
}

fn quote(bid: Decimal, ask: Decimal) -> Market {
    quote_with_depth(bid, ask, dec!(100), dec!(100))
}

fn quote_with_depth(bid: Decimal, ask: Decimal, bid_size: Decimal, ask_size: Decimal) -> Market {
    let mid = (bid + ask) / dec!(2);
    Market {
        ticker: Ticker {
            bid: Some(bid),
            ask: Some(ask),
            last: Some(mid),
            mark: mid,
            index: mid,
        },
        book: OrderBook {
            asks: vec![level(ask, ask_size)],
            bids: vec![level(bid, bid_size)],
        },
    }
}

/// A 10x PF_XBTUSD order with no prices set.
fn order(side: OrderSide, order_type: OrderType, size: Decimal) -> OrderRequest {
    OrderRequest {
        leverage: Some(lev(dec!(10))),
        ..OrderRequest::new(side, xbt(), order_type, size)
    }
}

fn limit(side: OrderSide, size: Decimal, price: Decimal) -> OrderRequest {
    OrderRequest {
        price: Some(price),
        ..order(side, OrderType::Limit, size)
    }
}

fn triggered(
    side: OrderSide,
    size: Decimal,
    order_type: OrderType,
    stop_price: Decimal,
) -> OrderRequest {
    OrderRequest {
        stop_price: Some(stop_price),
        trigger_signal: Some(TriggerSignal::Last),
        ..order(side, order_type, size)
    }
}

fn amend(id: &OrderId) -> OrderAmendRequest {
    OrderAmendRequest {
        order_id: id.clone(),
        size: None,
        price: None,
        stop_price: None,
    }
}

fn position(symbol: Perpetual, side: PositionSide, entry: Decimal) -> Position {
    let now = Utc::now();
    Position {
        symbol,
        side,
        size: Decimal::ONE,
        entry_price: entry,
        leverage: lev(dec!(10)),
        unrealized_funding: Decimal::ZERO,
        last_funding_time: now,
        created_at: now,
        updated_at: now,
    }
}

/// A resting 1-lot PF_XBTUSD order pushed straight onto the book.
fn resting(id: &str, side: OrderSide, order_type: OrderType, stop_price: Decimal) -> Order {
    let now = Utc::now();
    Order {
        id: OrderId::from(id),
        symbol: xbt(),
        side,
        size: Decimal::ONE,
        order_type,
        price: None,
        stop_price: Some(stop_price),
        trigger_signal: Some(TriggerSignal::Last),
        client_order_id: None,
        reduce_only: false,
        leverage: lev(dec!(10)),
        reserved_margin: stop_price / dec!(10),
        trailing_stop_max_deviation: None,
        trailing_stop_deviation_unit: None,
        trailing_anchor: None,
        created_at: now,
        updated_at: now,
    }
}

fn prices(entries: &[(Perpetual, Decimal)]) -> HashMap<Perpetual, Decimal> {
    entries.iter().cloned().collect()
}

fn marks(mark: &[(Perpetual, Decimal)], last: &[(Perpetual, Decimal)]) -> Marks {
    Marks {
        mark: prices(mark),
        last: prices(last),
        ..Marks::default()
    }
}

fn reconcile_at(s: &mut MarginAccount, price: Decimal) -> Reconciliation {
    s.reconcile(&marks(&[(xbt(), price)], &[(xbt(), price)]))
}

fn cancelled_events(s: &MarginAccount) -> impl Iterator<Item = &HistoryEvent> {
    s.history
        .iter()
        .filter(|h| h.kind == HistoryKind::OrderCancelled)
}

#[test]
fn a_terms_update_applies_over_the_starting_terms() {
    let mut s = test_state();
    s.collateral = dec!(1);
    let terms = s
        .reset_terms(TermsUpdate {
            collateral: Some(dec!(2500)),
            currency: Some("eur".into()),
            ..TermsUpdate::default()
        })
        .unwrap();
    assert_eq!((terms.collateral(), terms.currency()), (dec!(2500), "EUR"));
    assert_eq!(terms.fee_rate(), TEST_FEE_RATE);
}

#[test]
fn leverage_resolution_preference_fallback() {
    let s = with_xbt_preference(test_state());
    let req = OrderRequest::new(Buy, xbt(), OrderType::Market, Decimal::ONE);
    assert_eq!(s.resolve_leverage(&req).unwrap(), lev(dec!(10)));
}

#[test]
fn leverage_resolution_fails_when_unset() {
    let req = OrderRequest::new(Buy, xbt(), OrderType::Market, Decimal::ONE);
    assert!(matches!(
        test_state().resolve_leverage(&req),
        Err(FuturesError::LeverageUnset { .. })
    ));
}

#[test]
fn market_buy_opens_long() {
    let mut s = with_xbt_preference(test_state());
    let result = s
        .place_unmarked(
            order(Buy, OrderType::Market, Decimal::ONE),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();
    assert_eq!(result.status, OrderStatus::Filled);
    assert_eq!(result.fills.len(), 1);
    assert_eq!(result.fills[0].side, Buy);
    assert_eq!(s.positions.len(), 1);
    assert_eq!(s.positions[0].side, PositionSide::Long);
    assert_eq!(s.positions[0].size, Decimal::ONE);
}

#[test]
fn an_order_above_the_money_cap_is_refused_rather_than_overflowing() {
    let mut s = with_xbt_preference(test_state());
    let err = s
        .place_unmarked(
            order(Buy, OrderType::Market, MAX_MONEY + Decimal::ONE),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        FuturesError::Money(MoneyError::AboveCap { .. })
    ));
}

#[test]
fn a_price_stop_or_amend_above_the_money_cap_is_refused() {
    let mut s = with_xbt_preference(test_state());
    let snap = quote(dec!(49900), dec!(50000));
    let over = MAX_MONEY + Decimal::ONE;
    assert!(matches!(
        s.place_unmarked(limit(Buy, Decimal::ONE, over), &snap),
        Err(FuturesError::Money(MoneyError::AboveCap { .. }))
    ));
    assert!(matches!(
        s.place_unmarked(triggered(Buy, Decimal::ONE, OrderType::Stop, over), &snap),
        Err(FuturesError::Money(MoneyError::AboveCap { .. }))
    ));
    let placed = s
        .place_unmarked(limit(Buy, dec!(0.1), dec!(48000)), &snap)
        .unwrap();
    for req in [
        OrderAmendRequest {
            size: Some(over),
            ..amend(&placed.order_id)
        },
        OrderAmendRequest {
            price: Some(over),
            ..amend(&placed.order_id)
        },
        OrderAmendRequest {
            stop_price: Some(over),
            ..amend(&placed.order_id)
        },
    ] {
        assert!(matches!(
            s.amend_unmarked(req),
            Err(FuturesError::Money(MoneyError::AboveCap { .. }))
        ));
    }
}

#[test]
fn an_ioc_or_fok_never_fills_past_its_limit_when_ticker_and_book_disagree() {
    // The ticker asks 50100 while the book still rests depth at 50000.
    let book = quote(dec!(49900), dec!(50000));
    let snap = Market {
        ticker: Ticker {
            ask: Some(dec!(50100)),
            ..book.ticker.clone()
        },
        ..book
    };
    for order_type in [OrderType::Ioc, OrderType::Fok] {
        let mut s = test_state();
        let req = OrderRequest {
            price: Some(dec!(50000)),
            ..order(Buy, order_type, dec!(0.1))
        };
        let placed = s.place_unmarked(req, &snap).unwrap();
        assert_eq!(placed.fills[0].price, dec!(50000), "{order_type}");
    }
}

#[test]
fn a_reduce_only_stop_fills_what_is_left_of_a_partly_closed_position() {
    let mut s = test_state();
    let snap = quote(dec!(50000), dec!(50000));
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.2)), &snap)
        .unwrap();
    let stop = OrderRequest {
        reduce_only: true,
        ..triggered(Sell, dec!(0.2), OrderType::Stop, dec!(49000))
    };
    s.place_unmarked(stop, &snap).unwrap();
    // Half the long closes by hand before the stop fires.
    s.place_unmarked(order(Sell, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();

    let at = [(xbt(), dec!(48500))];
    let result = s.reconcile(&marks(&at, &at));
    assert_eq!(result.fills.len(), 1);
    assert_eq!(result.fills[0].size, dec!(0.1));
    assert!(s.positions.is_empty(), "the stop flattened the rest");
    let dropped: Vec<_> = cancelled_events(&s).map(|h| h.details.as_str()).collect();
    assert_eq!(dropped.len(), 1, "the unfilled 0.1 is accounted for");
    assert!(
        dropped[0].contains("filled 0.10000000 of 0.20000000"),
        "{}",
        dropped[0]
    );
}

#[test]
fn an_amend_is_checked_at_the_marks_the_account_was_reconciled_at() {
    let mut s = account_with(dec!(1000));
    let snap = quote(dec!(50000), dec!(50000));
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();
    let eth_limit = OrderRequest {
        symbol: eth(),
        ..limit(Buy, dec!(0.1), dec!(2000))
    };
    let placed = s
        .place_unmarked(eth_limit, &quote(dec!(3000), dec!(3000)))
        .unwrap();
    let bigger = || OrderAmendRequest {
        size: Some(Decimal::ONE),
        ..amend(&placed.order_id)
    };
    // The long is down 500 at 45000, which leaves nothing for a bigger order.
    let down = marks(&[(xbt(), dec!(45000))], &[]);
    assert!(matches!(
        s.amend_order(bigger(), None, &down),
        Err(FuturesError::InsufficientMargin { .. })
    ));
    assert!(
        s.amend_order(bigger(), None, &Marks::default()).is_ok(),
        "valued at entry it fits"
    );
}

#[test]
fn an_add_on_is_margined_at_the_leverage_its_position_keeps() {
    let mut s = account_with(dec!(30000));
    let snap = quote(dec!(50000), dec!(50000));
    let at = |x| OrderRequest {
        leverage: Some(lev(x)),
        ..order(Buy, OrderType::Market, Decimal::ONE)
    };
    // 25000 of the 30000 backs the 2x long; at 2x one more needs 25000 too.
    s.place_unmarked(at(dec!(2)), &snap).unwrap();
    assert!(matches!(
        s.place_unmarked(at(dec!(50)), &snap),
        Err(FuturesError::InsufficientMargin { .. })
    ));
    assert_eq!(s.positions[0].size, Decimal::ONE);
}

#[test]
fn an_amend_cannot_grow_a_reduce_only_past_its_position() {
    let mut s = test_state();
    let snap = quote(dec!(50000), dec!(50000));
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.2)), &snap)
        .unwrap();
    let stop = OrderRequest {
        reduce_only: true,
        ..triggered(Sell, dec!(0.2), OrderType::Stop, dec!(45000))
    };
    let placed = s.place_unmarked(stop, &snap).unwrap();
    let to = |size| OrderAmendRequest {
        size: Some(size),
        ..amend(&placed.order_id)
    };
    assert!(matches!(
        s.amend_unmarked(to(dec!(0.3))),
        Err(FuturesError::ReduceExceedsPosition { .. })
    ));
    assert!(s.amend_unmarked(to(dec!(0.1))).is_ok());
}

#[test]
fn an_amend_can_shrink_a_reduce_only_that_outgrew_its_position() {
    let mut s = test_state();
    let snap = quote(dec!(50000), dec!(50000));
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.2)), &snap)
        .unwrap();
    let stop = OrderRequest {
        reduce_only: true,
        ..triggered(Sell, dec!(0.2), OrderType::Stop, dec!(45000))
    };
    let placed = s.place_unmarked(stop, &snap).unwrap();
    // Half the long closes by hand, leaving the 0.2 stop larger than it.
    s.place_unmarked(order(Sell, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();

    let shrunk = s
        .amend_unmarked(OrderAmendRequest {
            size: Some(dec!(0.15)),
            ..amend(&placed.order_id)
        })
        .unwrap();
    assert_eq!(shrunk.size, dec!(0.15));
}

/// A 0.1 long at `held`x, then a 0.5 limit add-on to it at 48000 and `added`x.
fn long_with_add_on(s: &mut MarginAccount, held: Decimal, added: Decimal) -> OrderId {
    let snap = quote(dec!(50000), dec!(50000));
    let at = |x, req| OrderRequest {
        leverage: Some(lev(x)),
        ..req
    };
    s.place_unmarked(at(held, order(Buy, OrderType::Market, dec!(0.1))), &snap)
        .unwrap();
    s.place_unmarked(at(added, limit(Buy, dec!(0.5), dec!(48000))), &snap)
        .unwrap()
        .order_id
}

#[test]
fn a_resting_add_on_reserves_at_the_lower_of_its_own_and_its_positions_leverage() {
    for (held, added) in [(dec!(50), dec!(2)), (dec!(2), dec!(50))] {
        let mut s = account_with(dec!(30000));
        long_with_add_on(&mut s, held, added);
        assert_eq!(
            s.open_orders[0].reserved_margin,
            dec!(12000),
            "{held}x position, {added}x add-on: held at 2x"
        );
    }
}

#[test]
fn a_resting_add_on_still_fills_after_its_higher_leverage_position_closes() {
    // With its reserve released, the ETH loss leaves 11645 free, short of the
    // 12000 the add-on needs at its own 2x: the reserve has to cover it.
    let mut s = account_with(dec!(15150));
    s.positions.push(Position {
        leverage: lev(dec!(1)),
        ..position(eth(), PositionSide::Long, dec!(3000))
    });
    long_with_add_on(&mut s, dec!(50), dec!(2));
    s.place_unmarked(
        order(Sell, OrderType::Market, dec!(0.1)),
        &quote(dec!(50000), dec!(50000)),
    )
    .unwrap();

    let at = [(xbt(), dec!(48000)), (eth(), dec!(2500))];
    assert_eq!(s.reconcile(&marks(&at, &at)).fills.len(), 1);
    let long = s.positions.iter().find(|p| p.symbol == xbt()).unwrap();
    assert_eq!((long.size, long.leverage), (dec!(0.5), lev(dec!(2))));
}

#[test]
fn a_price_edit_keeps_a_resting_add_on_reserved_at_its_own_lower_leverage() {
    let mut s = account_with(dec!(30000));
    let id = long_with_add_on(&mut s, dec!(50), dec!(2));
    let edited = s
        .amend_unmarked(OrderAmendRequest {
            price: Some(dec!(47000)),
            ..amend(&id)
        })
        .unwrap();
    assert_eq!(edited.reserved_margin, dec!(11750));
}

#[test]
fn an_order_is_checked_at_the_marks_the_account_was_reconciled_at() {
    let mut s = account_with(dec!(1000));
    let snap = quote(dec!(50000), dec!(50000));
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();
    // 500 of the 1000 backs the long, and at 45000 it is down 500 more.
    let down = marks(&[(xbt(), dec!(45000))], &[]);
    let eth_buy = OrderRequest {
        symbol: eth(),
        ..order(Buy, OrderType::Market, dec!(0.1))
    };
    let eth_quote = quote(dec!(3000), dec!(3000));
    assert!(matches!(
        s.place_order(eth_buy.clone(), &eth_quote, &down),
        Err(FuturesError::InsufficientMargin { .. })
    ));
    assert!(
        s.place_order(eth_buy, &eth_quote, &Marks::default())
            .is_ok(),
        "valued at entry it fits"
    );
}

#[test]
fn same_side_aggregates_weighted_entry() {
    let mut s = account_with(dec!(100000));
    s.place_unmarked(
        order(Buy, OrderType::Market, Decimal::ONE),
        &quote(dec!(49900), dec!(50000)),
    )
    .unwrap();
    s.place_unmarked(
        order(Buy, OrderType::Market, Decimal::ONE),
        &quote(dec!(51900), dec!(52000)),
    )
    .unwrap();
    assert_eq!(s.positions.len(), 1);
    assert_eq!(s.positions[0].size, dec!(2));
    assert_eq!(s.positions[0].entry_price, dec!(51000));
}

#[test]
fn opposite_side_reduces_and_closes() {
    let mut s = test_state();
    s.place_unmarked(
        order(Sell, OrderType::Market, dec!(2)),
        &quote(dec!(49900), dec!(50000)),
    )
    .unwrap();
    assert_eq!(s.positions[0].side, PositionSide::Short);

    let result = s
        .place_unmarked(
            order(Buy, OrderType::Market, Decimal::ONE),
            &quote(dec!(48900), dec!(49000)),
        )
        .unwrap();
    assert_eq!(s.positions.len(), 1);
    assert_eq!(s.positions[0].side, PositionSide::Short);
    assert_eq!(s.positions[0].size, Decimal::ONE);
    let pnl = result.fills[0].realized_pnl.unwrap();
    assert!(pnl > Decimal::ZERO, "a short closed lower is a profit");
}

#[test]
fn opposite_side_overfill_flips_direction() {
    let mut s = account_with(dec!(100000));
    s.place_unmarked(
        order(Sell, OrderType::Market, Decimal::ONE),
        &quote(dec!(49900), dec!(50000)),
    )
    .unwrap();
    let result = s
        .place_unmarked(
            order(Buy, OrderType::Market, dec!(3)),
            &quote(dec!(47900), dec!(48000)),
        )
        .unwrap();
    assert_eq!(s.positions.len(), 1);
    assert_eq!(s.positions[0].side, PositionSide::Long);
    assert_eq!(s.positions[0].size, dec!(2));
    assert!(result.fills[0].realized_pnl.is_some());
}

#[test]
fn post_only_rejects_crossing() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(50100)),
        ..order(Buy, OrderType::Post, Decimal::ONE)
    };
    assert!(matches!(
        s.place_unmarked(req, &quote(dec!(49900), dec!(50000))),
        Err(FuturesError::PostOnlyWouldCross)
    ));
}

#[test]
fn fok_rejects_insufficient_depth() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(50000)),
        ..order(Buy, OrderType::Fok, Decimal::ONE)
    };
    let result = s
        .place_unmarked(
            req,
            &quote_with_depth(dec!(49900), dec!(50000), dec!(100), dec!(0.5)),
        )
        .unwrap();
    assert_eq!(result.status, OrderStatus::Rejected);
}

#[test]
fn ioc_partially_fills() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(50000)),
        ..order(Buy, OrderType::Ioc, Decimal::ONE)
    };
    let result = s
        .place_unmarked(
            req,
            &quote_with_depth(dec!(49900), dec!(50000), dec!(100), dec!(0.5)),
        )
        .unwrap();
    assert_eq!(result.status, OrderStatus::PartiallyFilled);
    assert_eq!(result.fills.len(), 1);
    assert_eq!(result.fills[0].size, dec!(0.5));
}

#[test]
fn margin_rejects_over_leveraged() {
    let mut s = account_with(dec!(100));
    let req = OrderRequest {
        leverage: Some(lev(dec!(2))),
        ..order(Buy, OrderType::Market, Decimal::ONE)
    };
    assert!(matches!(
        s.place_unmarked(req, &quote(dec!(49900), dec!(50000))),
        Err(FuturesError::InsufficientMargin { .. })
    ));
}

#[test]
fn reduce_only_rejects_no_position() {
    let mut s = test_state();
    let req = OrderRequest {
        reduce_only: true,
        ..order(Buy, OrderType::Market, Decimal::ONE)
    };
    assert!(matches!(
        s.place_unmarked(req, &quote(dec!(49900), dec!(50000))),
        Err(FuturesError::NothingToReduce)
    ));
}

#[test]
fn client_order_id_propagates() {
    let mut s = test_state();
    let req = OrderRequest {
        client_order_id: Some(ClientOrderId::from("my-signal-123")),
        ..order(Buy, OrderType::Market, Decimal::ONE)
    };
    let result = s
        .place_unmarked(req, &quote(dec!(49900), dec!(50000)))
        .unwrap();
    assert_eq!(
        result.fills[0]
            .client_order_id
            .as_ref()
            .map(ClientOrderId::as_str),
        Some("my-signal-123")
    );
}

#[test]
fn cancel_by_order_id() {
    let mut s = test_state();
    let result = s
        .place_unmarked(
            limit(Buy, Decimal::ONE, dec!(48000)),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();
    assert_eq!(s.open_orders.len(), 1);

    let cancelled = s
        .cancel_order(&CancelRequest::ById(result.order_id.clone()))
        .unwrap();
    assert_eq!(cancelled.id, result.order_id);
    assert!(s.open_orders.is_empty());
}

#[test]
fn cancel_by_client_order_id() {
    let mut s = test_state();
    let cid = ClientOrderId::from("test-cancel-cid");
    let req = OrderRequest {
        client_order_id: Some(cid.clone()),
        ..limit(Buy, Decimal::ONE, dec!(48000))
    };
    s.place_unmarked(req, &quote(dec!(49900), dec!(50000)))
        .unwrap();

    let cancelled = s
        .cancel_order(&CancelRequest::ByClientId(cid.clone()))
        .unwrap();
    assert_eq!(cancelled.client_order_id, Some(cid));
    assert!(s.open_orders.is_empty());
}

#[test]
fn cancelling_an_unknown_order_names_it() {
    let mut s = test_state();
    let err = s
        .cancel_order(&CancelRequest::ById(OrderId::from("FP-99999")))
        .unwrap_err();
    assert_eq!(err.to_string(), "order FP-99999 is not open");
}

#[test]
fn cancel_records_history_event() {
    let mut s = test_state();
    let result = s
        .place_unmarked(
            limit(Buy, Decimal::ONE, dec!(48000)),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();
    let history_before = s.history.len();

    s.cancel_order(&CancelRequest::ById(result.order_id))
        .unwrap();
    assert_eq!(s.history.len(), history_before + 1);
    let event = s.history.last().unwrap();
    assert_eq!(event.kind, HistoryKind::OrderCancelled);
    assert!(event.details.contains("User cancelled"));
}

#[test]
fn cancel_all_records_history_events() {
    let mut s = test_state();
    for _ in 0..3 {
        s.place_unmarked(
            limit(Buy, dec!(0.1), dec!(48000)),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();
    }
    let history_before = s.history.len();

    s.cancel_all(None);
    assert!(s.open_orders.is_empty());
    assert_eq!(s.history.len(), history_before + 3);
    assert!(
        s.history
            .iter()
            .rev()
            .take(3)
            .all(|h| h.kind == HistoryKind::OrderCancelled && h.details.contains("cancel-all"))
    );
}

#[test]
fn cancel_all_with_symbol_filter() {
    let mut s = test_state();
    let snap = quote(dec!(49900), dec!(50000));
    s.place_unmarked(limit(Buy, Decimal::ONE, dec!(48000)), &snap)
        .unwrap();
    let eth_order = OrderRequest {
        symbol: eth(),
        ..limit(Buy, Decimal::ONE, dec!(3000))
    };
    s.place_unmarked(eth_order, &snap).unwrap();

    let cancelled = s.cancel_all(Some("pf_xbtusd"));
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].symbol, xbt());
    assert_eq!(s.open_orders.len(), 1);
    assert_eq!(s.open_orders[0].symbol, eth());
}

#[test]
fn edit_order_updates_fields() {
    let mut s = test_state();
    let result = s
        .place_unmarked(
            limit(Buy, Decimal::ONE, dec!(48000)),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();

    s.amend_unmarked(OrderAmendRequest {
        size: Some(dec!(2)),
        price: Some(dec!(47000)),
        ..amend(&result.order_id)
    })
    .unwrap();
    assert_eq!(s.open_orders[0].size, dec!(2));
    assert_eq!(s.open_orders[0].price, Some(dec!(47000)));
}

fn trailing(side: OrderSide, max_deviation: Decimal, unit: DeviationUnit) -> OrderRequest {
    OrderRequest {
        trailing_stop_max_deviation: Some(max_deviation),
        trailing_stop_deviation_unit: Some(unit),
        ..order(side, OrderType::TrailingStop, Decimal::ONE)
    }
}

#[test]
fn a_trailing_stop_refuses_a_limit_price_as_live_does() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(40000)),
        ..trailing(Buy, dec!(2), DeviationUnit::Percent)
    };
    let result = s.place_unmarked(req, &quote(dec!(49900), dec!(50100)));
    assert!(matches!(
        result,
        Err(FuturesError::PriceNotAccepted {
            field: PriceField::Price,
            order_type: OrderType::TrailingStop
        })
    ));
    assert!(s.open_orders.is_empty());
}

#[test]
fn a_zero_price_on_a_trailing_stop_is_refused_as_not_accepted_not_as_zero() {
    let mut s = test_state();
    let req = OrderRequest {
        stop_price: Some(Decimal::ZERO),
        ..trailing(Buy, dec!(2), DeviationUnit::Percent)
    };
    let placed = s.place_unmarked(req, &quote(dec!(49900), dec!(50100)));
    assert!(
        matches!(placed, Err(FuturesError::PriceNotAccepted { .. })),
        "{placed:?}"
    );

    let id = s
        .place_unmarked(
            trailing(Buy, dec!(2), DeviationUnit::Percent),
            &quote(dec!(49900), dec!(50100)),
        )
        .unwrap()
        .order_id;
    let edit = s.amend_unmarked(OrderAmendRequest {
        price: Some(Decimal::ZERO),
        ..amend(&id)
    });
    assert!(
        matches!(edit, Err(FuturesError::PriceNotAccepted { .. })),
        "{edit:?}"
    );
}

#[test]
fn a_trailing_stop_refuses_a_custom_anchor_as_live_does() {
    let mut s = test_state();
    let req = OrderRequest {
        stop_price: Some(dec!(45000)),
        ..trailing(Buy, dec!(2), DeviationUnit::Percent)
    };
    let result = s.place_unmarked(req, &quote(dec!(49900), dec!(50100)));
    assert!(matches!(
        result,
        Err(FuturesError::PriceNotAccepted {
            field: PriceField::StopPrice,
            ..
        })
    ));
    assert!(s.open_orders.is_empty());
}

#[test]
fn a_trailing_stops_stop_price_is_its_trigger_level_as_the_anchor_trails() {
    let mut s = test_state();
    s.place_unmarked(
        trailing(Sell, dec!(2), DeviationUnit::Percent),
        &quote(dec!(49900), dec!(50100)),
    )
    .unwrap();
    assert_eq!(s.open_orders[0].stop_price, Some(dec!(49000)));

    reconcile_at(&mut s, dec!(52000));
    assert_eq!(s.open_orders[0].trailing_anchor, Some(dec!(52000)));
    assert_eq!(s.open_orders[0].stop_price, Some(dec!(50960)));

    assert!(reconcile_at(&mut s, dec!(50961)).fills.is_empty());
    assert_eq!(
        s.open_orders[0].stop_price,
        Some(dec!(50960)),
        "a pullback never lowers it"
    );
    assert_eq!(reconcile_at(&mut s, dec!(50960)).fills.len(), 1);
}

#[test]
fn a_trailing_stops_reserve_follows_its_stop_so_a_covered_order_still_fills() {
    // 4900 of 5000 reserved at the 49000 stop; the fill needs 5880 at 58800.
    let mut s = account_with(dec!(5000));
    s.place_unmarked(
        trailing(Sell, dec!(2), DeviationUnit::Percent),
        &quote(dec!(49900), dec!(50100)),
    )
    .unwrap();
    assert_eq!(s.open_orders[0].reserved_margin, dec!(4900));

    reconcile_at(&mut s, dec!(60000));
    assert_eq!(s.open_orders[0].reserved_margin, dec!(5880));
    let fired = reconcile_at(&mut s, dec!(58800));
    assert_eq!(fired.fills.len(), 1, "{:?}", s.history);
}

#[test]
fn a_sell_trailing_stop_whose_quote_deviation_reaches_zero_is_refused() {
    for max_deviation in [dec!(50000), dec!(80000)] {
        let mut s = test_state();
        let result = s.place_unmarked(
            trailing(Sell, max_deviation, DeviationUnit::QuoteCurrency),
            &quote(dec!(49900), dec!(50100)),
        );
        assert!(
            matches!(result, Err(FuturesError::DeviationPastZero { anchor, .. }) if anchor == dec!(50000)),
            "{max_deviation}: {result:?}"
        );
        assert!(s.open_orders.is_empty());
    }
}

#[test]
fn a_percent_trailing_stop_takes_live_kraken_range_boundaries_and_nothing_past_them() {
    for (max_deviation, accepted) in [
        (dec!(0.1), true),
        (dec!(50), true),
        (dec!(0.09), false),
        (dec!(50.01), false),
    ] {
        let mut s = test_state();
        let result = s.place_unmarked(
            trailing(Sell, max_deviation, DeviationUnit::Percent),
            &quote(dec!(49900), dec!(50100)),
        );
        if accepted {
            assert!(result.is_ok(), "{max_deviation}: {result:?}");
        } else {
            assert!(
                matches!(result, Err(FuturesError::Deviation(_))),
                "{max_deviation}: {result:?}"
            );
            assert!(s.open_orders.is_empty());
        }
    }
}

#[test]
fn a_trailing_stop_without_a_unit_is_held_to_the_percent_range() {
    let mut s = test_state();
    let req = OrderRequest {
        trailing_stop_deviation_unit: None,
        ..trailing(Buy, dec!(60), DeviationUnit::QuoteCurrency)
    };
    let result = s.place_unmarked(req, &quote(dec!(49900), dec!(50100)));
    assert!(
        matches!(result, Err(FuturesError::Deviation(_))),
        "{result:?}"
    );
}

#[test]
fn a_batch_rejects_only_the_row_whose_percent_deviation_is_out_of_range() {
    let mut s = test_state();
    let quotes = HashMap::from([(xbt(), quote(dec!(49900), dec!(50100)))]);
    let results = s.place_batch(
        vec![
            trailing(Sell, dec!(60), DeviationUnit::Percent),
            trailing(Sell, dec!(5), DeviationUnit::Percent),
        ],
        &quotes,
        &Marks::default(),
    );
    assert!(matches!(
        results[0].outcome,
        BatchOutcome::Rejected(FuturesError::Deviation(_))
    ));
    assert!(matches!(results[1].outcome, BatchOutcome::Placed(_)));
}

#[test]
fn a_buy_trailing_stops_trigger_level_sits_its_quote_deviation_above_the_anchor() {
    let mut s = test_state();
    s.place_unmarked(
        trailing(Buy, dec!(500), DeviationUnit::QuoteCurrency),
        &quote(dec!(49900), dec!(50100)),
    )
    .unwrap();
    assert_eq!(s.open_orders[0].stop_price, Some(dec!(50500)));
    reconcile_at(&mut s, dec!(48000));
    assert_eq!(s.open_orders[0].stop_price, Some(dec!(48500)));
}

#[test]
fn editing_a_trailing_stops_trigger_or_limit_price_is_refused_as_live_does() {
    let mut s = test_state();
    let placed = s
        .place_unmarked(
            trailing(Buy, dec!(2), DeviationUnit::Percent),
            &quote(dec!(49900), dec!(50100)),
        )
        .unwrap();
    let before = s.open_orders[0].clone();
    for (edit, refused) in [
        (
            OrderAmendRequest {
                stop_price: Some(dec!(85000)),
                ..amend(&placed.order_id)
            },
            PriceField::StopPrice,
        ),
        (
            OrderAmendRequest {
                price: Some(dec!(85000)),
                ..amend(&placed.order_id)
            },
            PriceField::Price,
        ),
    ] {
        assert!(matches!(
            s.amend_unmarked(edit),
            Err(FuturesError::PriceNotAccepted { field, .. }) if field == refused
        ));
    }
    assert_eq!(s.open_orders[0], before);
}

#[test]
fn a_trailing_stop_without_a_unit_measures_in_percent() {
    let mut s = test_state();
    let req = OrderRequest {
        trailing_stop_deviation_unit: None,
        ..trailing(Buy, dec!(2), DeviationUnit::QuoteCurrency)
    };
    s.place_unmarked(req, &quote(dec!(49900), dec!(50100)))
        .unwrap();
    let resting = &s.open_orders[0];
    assert_eq!(
        resting.trailing_stop_deviation_unit,
        Some(DeviationUnit::Percent)
    );
    assert_eq!(resting.stop_price, Some(dec!(51000)));
}

#[test]
fn a_trailing_stop_can_start_from_any_selected_price_on_a_new_symbol() {
    let mut market = quote(dec!(49900), dec!(50000));
    market.ticker.last = Some(dec!(49950));
    market.ticker.mark = dec!(49930);
    market.ticker.index = dec!(49940);

    for (signal, anchor) in [
        (None, dec!(49950)),
        (Some(TriggerSignal::Last), dec!(49950)),
        (Some(TriggerSignal::Mark), dec!(49930)),
        (Some(TriggerSignal::Index), dec!(49940)),
    ] {
        for side in [Buy, Sell] {
            let mut state = test_state();
            let req = OrderRequest {
                trigger_signal: signal,
                ..trailing(side, dec!(50), DeviationUnit::QuoteCurrency)
            };
            let placed = state.place_unmarked(req, &market).unwrap();
            let resting = &state.open_orders[0];
            let stop = match side {
                Buy => anchor + dec!(50),
                Sell => anchor - dec!(50),
            };
            assert_eq!(placed.status, OrderStatus::Open);
            assert_eq!(resting.trailing_anchor, Some(anchor));
            assert_eq!(resting.stop_price, Some(stop));
            assert_eq!(resting.reserved_margin, stop / dec!(10));
        }
    }
}

#[test]
fn a_saved_sell_trailing_stop_past_zero_never_reserves_negative_margin() {
    let mut state = test_state();
    state
        .place_unmarked(
            trailing(Sell, dec!(2), DeviationUnit::Percent),
            &quote(dec!(49900), dec!(50100)),
        )
        .unwrap();
    state.open_orders[0].trailing_stop_max_deviation = Some(dec!(150));
    reconcile_at(&mut state, dec!(50000));
    assert_eq!(state.open_orders[0].reserved_margin, Decimal::ZERO);
}

fn trailing_on(signal: TriggerSignal) -> OrderRequest {
    OrderRequest {
        trigger_signal: Some(signal),
        ..trailing(Buy, dec!(2), DeviationUnit::Percent)
    }
}

#[test]
fn a_trailing_stop_on_an_unpriced_index_starts_from_the_mark() {
    let mut market = quote(dec!(49900), dec!(50000));
    market.ticker.index = Decimal::ZERO;
    market.ticker.mark = dec!(49930);
    let mut state = test_state();
    state
        .place_unmarked(trailing_on(TriggerSignal::Index), &market)
        .unwrap();
    assert_eq!(
        state.open_orders[0].trailing_anchor,
        Some(market.ticker.mark)
    );
}

#[test]
fn a_trailing_stop_with_no_positive_signal_or_mark_is_refused() {
    let mut market = quote(dec!(49900), dec!(50000));
    market.ticker.mark = Decimal::ZERO;
    let mut state = test_state();
    let result = state.place_unmarked(trailing_on(TriggerSignal::Mark), &market);
    assert!(matches!(
        result,
        Err(FuturesError::UnpricedTrigger { symbol, signal: TriggerSignal::Mark }) if symbol == xbt()
    ));
    assert!(state.open_orders.is_empty());
}

#[test]
fn a_trailing_stop_missing_its_deviation_is_refused_before_the_market_is_read() {
    let mut market = quote(dec!(49900), dec!(50000));
    market.ticker.mark = Decimal::ZERO;
    let req = OrderRequest {
        trailing_stop_max_deviation: None,
        ..trailing_on(TriggerSignal::Mark)
    };
    assert!(matches!(
        test_state().place_unmarked(req, &market),
        Err(FuturesError::DeviationRequired)
    ));
}

#[test]
fn stop_and_take_profit_still_require_a_stop_price() {
    let mut state = test_state();
    let market = quote(dec!(49900), dec!(50000));
    for order_type in [OrderType::Stop, OrderType::TakeProfit] {
        let req = order(Buy, order_type, Decimal::ONE);
        assert!(matches!(
            state.place_unmarked(req, &market),
            Err(FuturesError::StopPriceRequired { order_type: refused }) if refused == order_type
        ));
    }
    assert!(state.open_orders.is_empty());
}

#[test]
fn a_triggered_order_nets_its_margin_against_an_opposite_position() {
    // Limit orders and edits already netted; a stop reserved the full
    // notional, and its first edit dropped the reserve to zero. Ported
    // from GitHub PR #56.
    let mut s = test_state();
    let snap = quote(dec!(82700), dec!(82800));
    s.place_unmarked(order(Sell, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();
    let used_after_short = s.used_margin();

    let placed = s
        .place_unmarked(
            triggered(Buy, dec!(0.1), OrderType::Stop, dec!(85000)),
            &snap,
        )
        .unwrap();
    assert_eq!(s.open_orders[0].reserved_margin, Decimal::ZERO);
    assert_eq!(s.used_margin(), used_after_short);

    // Only the 0.2 that exceeds the short is new exposure.
    s.amend_unmarked(OrderAmendRequest {
        size: Some(dec!(0.3)),
        ..amend(&placed.order_id)
    })
    .unwrap();
    assert_eq!(
        s.open_orders[0].reserved_margin,
        dec!(0.2) * dec!(85000) / dec!(10)
    );
}

#[test]
fn a_stop_limit_reserves_margin_at_its_limit_price() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(86000)),
        ..triggered(Buy, Decimal::ONE, OrderType::Stop, dec!(85000))
    };
    let placed = s
        .place_unmarked(req, &quote(dec!(82700), dec!(82800)))
        .unwrap();
    let limit_margin = dec!(86000) / dec!(10);
    assert_eq!(s.open_orders[0].reserved_margin, limit_margin);

    s.amend_unmarked(OrderAmendRequest {
        stop_price: Some(dec!(85500)),
        ..amend(&placed.order_id)
    })
    .unwrap();
    assert_eq!(s.open_orders[0].reserved_margin, limit_margin);
}

#[test]
fn a_triggered_order_is_cancelled_when_its_netted_position_is_gone() {
    // Both legs of a bracket net to zero against the short. Once the stop
    // closes it, the take-profit would open a long nobody reserved for.
    let mut s = account_with(dec!(500));
    let snap = quote(dec!(82700), dec!(82800));
    let at_20x = |req: OrderRequest| OrderRequest {
        leverage: Some(lev(dec!(20))),
        ..req
    };
    s.place_unmarked(at_20x(order(Sell, OrderType::Market, dec!(0.1))), &snap)
        .unwrap();
    for (order_type, stop) in [
        (OrderType::Stop, dec!(85000)),
        (OrderType::TakeProfit, dec!(80000)),
    ] {
        s.place_unmarked(at_20x(triggered(Buy, dec!(0.1), order_type, stop)), &snap)
            .unwrap();
    }
    assert_eq!(reconcile_at(&mut s, dec!(85000)).fills.len(), 1);
    assert!(s.positions.is_empty());

    // 0.1 * 80000 / 20 = 400 of margin, against under 300 of collateral.
    assert!(reconcile_at(&mut s, dec!(80000)).fills.is_empty());
    assert!(s.positions.is_empty());
    assert!(s.open_orders.is_empty());
    assert!(cancelled_events(&s).any(|h| h.details.contains("insufficient margin")));
}

#[test]
fn a_stale_stop_fills_when_the_margin_its_close_frees_covers_the_reverse() {
    // Before the close, free margin is 294 after fees against the 380
    // the reverse needs; closing the 0.05 long frees its 400.
    let mut s = account_with(dec!(900));
    let snap = quote(dec!(80000), dec!(80000));
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();
    s.place_unmarked(
        triggered(Sell, dec!(0.1), OrderType::Stop, dec!(76000)),
        &snap,
    )
    .unwrap();
    s.place_unmarked(order(Sell, OrderType::Market, dec!(0.05)), &snap)
        .unwrap();

    assert_eq!(reconcile_at(&mut s, dec!(76000)).fills.len(), 1);
    assert!(s.open_orders.is_empty());
    let positions: Vec<_> = s.positions.iter().map(|p| (p.side, p.size)).collect();
    assert_eq!(positions, [(PositionSide::Short, dec!(0.05))]);
}

#[test]
fn a_fully_reserved_stop_fills_when_the_price_gaps_past_it() {
    // The reserve was 8500 at the stop; at the 86000 fill a fresh check
    // would need 8600 of the 8550 collateral.
    let mut s = account_with(dec!(8550));
    s.place_unmarked(
        triggered(Buy, Decimal::ONE, OrderType::Stop, dec!(85000)),
        &quote(dec!(82700), dec!(82800)),
    )
    .unwrap();
    assert_eq!(s.open_orders[0].reserved_margin, dec!(8500));

    assert_eq!(reconcile_at(&mut s, dec!(86000)).fills.len(), 1);
    assert_eq!(s.positions.len(), 1);
}

#[test]
fn a_fully_reserved_stop_fills_after_another_position_loses_value() {
    // The ETH loss leaves 8200 free once the stop's 8500 reserve is
    // released; the reserve, not the free margin, covers the stop.
    let mut s = account_with(dec!(9000));
    s.positions
        .push(position(eth(), PositionSide::Long, dec!(3000)));
    s.place_unmarked(
        triggered(Buy, Decimal::ONE, OrderType::Stop, dec!(85000)),
        &quote(dec!(82700), dec!(82800)),
    )
    .unwrap();

    let both = [(xbt(), dec!(85000)), (eth(), dec!(2500))];
    let result = s.reconcile(&marks(&both, &both));
    assert_eq!(result.fills.len(), 1);
    assert!(s.positions.iter().any(|p| p.symbol == xbt()));
}

#[test]
fn edit_order_updates_stop_price() {
    let mut s = test_state();
    let req = OrderRequest {
        trigger_signal: None,
        ..triggered(Buy, Decimal::ONE, OrderType::Stop, dec!(48000))
    };
    let placed = s
        .place_unmarked(req, &quote(dec!(49900), dec!(50000)))
        .unwrap();
    assert_eq!(s.open_orders[0].stop_price, Some(dec!(48000)));

    s.amend_unmarked(OrderAmendRequest {
        stop_price: Some(dec!(47000)),
        ..amend(&placed.order_id)
    })
    .unwrap();
    assert_eq!(s.open_orders[0].stop_price, Some(dec!(47000)));
}

#[test]
fn unrealized_pnl_sign_correct() {
    let long = position(xbt(), PositionSide::Long, dec!(50000));
    assert!(long.unrealized_pnl(dec!(51000)) > Decimal::ZERO);
    assert!(long.unrealized_pnl(dec!(49000)) < Decimal::ZERO);

    let short = position(xbt(), PositionSide::Short, dec!(50000));
    assert!(short.unrealized_pnl(dec!(49000)) > Decimal::ZERO);
    assert!(short.unrealized_pnl(dec!(51000)) < Decimal::ZERO);
}

#[test]
fn liquidation_price_computation() {
    let pos = position(xbt(), PositionSide::Long, dec!(50000));
    let expected = dec!(50000) * (Decimal::ONE - dec!(0.1) + dec!(0.02));
    assert_eq!(pos.liquidation_price(dec!(0.02)), expected);
}

#[test]
fn reconciliation_liquidates_breached_position() {
    let mut s = test_state();
    s.positions
        .push(position(xbt(), PositionSide::Long, dec!(50000)));
    let breached = s.positions[0].liquidation_price(dec!(0.02)) - dec!(100);

    let result = s.reconcile(&marks(&[(xbt(), breached)], &[(xbt(), breached)]));
    assert_eq!(result.liquidations.len(), 1);
    assert_eq!(
        result.liquidations[0].side, Sell,
        "a long closes with a sell"
    );
    assert_eq!(result.liquidations[0].kind, FillKind::Liquidation);
    assert!(s.positions.is_empty());
}

#[test]
fn batch_order_sequential_margin() {
    let mut s = test_state();
    let at_2x = |size| OrderRequest {
        leverage: Some(lev(dec!(2))),
        ..order(Buy, OrderType::Market, size)
    };
    let quotes = HashMap::from([(xbt(), quote(dec!(49900), dec!(50000)))]);

    let results = s.place_batch(
        vec![at_2x(dec!(0.3)), at_2x(dec!(100))],
        &quotes,
        &Marks::default(),
    );
    assert!(matches!(results[0].outcome, BatchOutcome::Placed(_)));
    assert!(matches!(
        results[1].outcome,
        BatchOutcome::Rejected(FuturesError::InsufficientMargin { .. })
    ));
}

#[test]
fn a_batch_row_without_a_quote_has_no_market_data() {
    let mut s = test_state();
    let results = s.place_batch(
        vec![order(Buy, OrderType::Market, Decimal::ONE)],
        &HashMap::new(),
        &Marks::default(),
    );
    assert!(matches!(results[0].outcome, BatchOutcome::NoMarketData));
}

#[test]
fn fee_deducted_on_market_order() {
    let mut s = test_state();
    let initial = s.collateral;
    let result = s
        .place_unmarked(
            order(Buy, OrderType::Market, Decimal::ONE),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();
    let fee = result.fills[0].fee;
    assert_eq!(fee, dec!(50000) * TEST_FEE_RATE.get());
    assert_eq!(s.collateral, initial - fee);
}

#[test]
fn serialization_roundtrip() {
    let mut s = with_xbt_preference(test_state());
    s.place_unmarked(
        limit(Sell, dec!(0.1), dec!(51000)),
        &quote(dec!(49900), dec!(50000)),
    )
    .unwrap();
    let json = serde_json::to_string_pretty(&s).unwrap();
    assert_eq!(serde_json::from_str::<MarginAccount>(&json).unwrap(), s);
    assert!(json.contains(r#""collateral": "10000""#), "{json}");
}

#[test]
fn every_enum_spells_display_and_serde_the_same() {
    fn check<T: serde::Serialize + std::fmt::Display>(value: T, expected: &str) {
        assert_eq!(value.to_string(), expected);
        assert_eq!(
            serde_json::to_value(&value).unwrap(),
            serde_json::json!(expected)
        );
    }
    check(PositionSide::Long, "long");
    check(OrderStatus::PartiallyFilled, "partially_filled");
    check(FillKind::LimitFill, "limit_fill");
    check(HistoryKind::OrderCancelled, "order_cancelled");
    check(HistoryKind::RealizedPnl, "realized_pnl");
    check(DeviationUnit::QuoteCurrency, "quote_currency");
    check(OrderType::TakeProfit, "take-profit");
    check(OrderType::TrailingStop, "trailing-stop");
    check(TriggerSignal::Index, "index");
    check(Buy, "buy");
}

#[test]
fn empty_orderbook_returns_zero_depth() {
    assert_eq!(
        executable_depth(&[], Buy, dec!(50000), Decimal::ONE),
        Decimal::ZERO
    );
}

#[test]
fn depth_uses_correct_side_for_buy() {
    let asks = [level(dec!(50000), dec!(0.5)), level(dec!(50100), dec!(0.5))];
    assert_eq!(
        executable_depth(&asks, Buy, dec!(50100), dec!(2)),
        Decimal::ONE
    );
}

#[test]
fn depth_uses_correct_side_for_sell() {
    let bids = [level(dec!(49900), dec!(0.5)), level(dec!(49800), dec!(0.5))];
    assert_eq!(
        executable_depth(&bids, Sell, dec!(49800), dec!(2)),
        Decimal::ONE
    );
}

#[test]
fn leverage_threads_to_new_position() {
    let mut s = test_state();
    s.set_leverage(xbt(), lev(dec!(5)));
    s.place_unmarked(
        order(Buy, OrderType::Market, Decimal::ONE),
        &quote(dec!(49900), dec!(50000)),
    )
    .unwrap();
    assert_eq!(s.positions[0].leverage, lev(dec!(10)));
}

#[test]
fn flip_uses_order_leverage_not_old_position() {
    let mut s = account_with(dec!(100000));
    s.place_unmarked(
        order(Sell, OrderType::Market, Decimal::ONE),
        &quote(dec!(49900), dec!(50000)),
    )
    .unwrap();
    let at_5x = OrderRequest {
        leverage: Some(lev(dec!(5))),
        ..order(Buy, OrderType::Market, dec!(3))
    };
    s.place_unmarked(at_5x, &quote(dec!(47900), dec!(48000)))
        .unwrap();
    assert_eq!(s.positions.len(), 1);
    assert_eq!(s.positions[0].side, PositionSide::Long);
    assert_eq!(s.positions[0].leverage, lev(dec!(5)));
}

#[test]
fn edit_order_recalculates_margin() {
    let mut s = test_state();
    let result = s
        .place_unmarked(
            limit(Buy, Decimal::ONE, dec!(48000)),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();
    let old_margin = s.open_orders[0].reserved_margin;

    s.amend_unmarked(OrderAmendRequest {
        size: Some(dec!(2)),
        ..amend(&result.order_id)
    })
    .unwrap();
    let new_margin = s.open_orders[0].reserved_margin;
    assert!(new_margin > old_margin);
    assert_eq!(new_margin, dec!(2) * dec!(48000) / dec!(10));
}

#[test]
fn edit_order_rejects_if_margin_insufficient() {
    let mut s = account_with(dec!(5000));
    let result = s
        .place_unmarked(
            limit(Buy, dec!(0.5), dec!(48000)),
            &quote(dec!(49900), dec!(50000)),
        )
        .unwrap();

    let edit = s.amend_unmarked(OrderAmendRequest {
        size: Some(dec!(100)),
        ..amend(&result.order_id)
    });
    assert!(matches!(edit, Err(FuturesError::InsufficientMargin { .. })));
    assert_eq!(s.open_orders[0].size, dec!(0.5));
}

#[test]
fn trigger_signal_differentiation() {
    let mut s = test_state();
    s.open_orders.push(Order {
        trigger_signal: Some(TriggerSignal::Mark),
        ..resting("STOP-MARK", Buy, OrderType::Stop, dec!(51000))
    });

    let last = [(xbt(), dec!(52000))];
    let result = s.reconcile(&marks(&[(xbt(), dec!(49000))], &last));
    assert!(
        result.fills.is_empty(),
        "mark 49000 < 51000 must not trigger"
    );
    assert_eq!(s.open_orders.len(), 1);

    let result = s.reconcile(&marks(&[(xbt(), dec!(51500))], &last));
    assert_eq!(result.fills.len(), 1, "mark 51500 >= 51000 triggers");
    assert!(s.open_orders.is_empty());
}

#[test]
fn trailing_stop_anchor_updates() {
    let mut s = test_state();
    s.positions
        .push(position(xbt(), PositionSide::Short, dec!(50000)));
    s.open_orders.push(Order {
        trailing_stop_max_deviation: Some(dec!(500)),
        trailing_stop_deviation_unit: Some(DeviationUnit::QuoteCurrency),
        trailing_anchor: Some(dec!(49000)),
        ..resting("TS-1", Buy, OrderType::TrailingStop, dec!(49000))
    });

    s.reconcile(&marks(&[(xbt(), dec!(48000))], &[(xbt(), dec!(48000))]));
    assert_eq!(s.open_orders.len(), 1);
    assert_eq!(
        s.open_orders[0].trailing_anchor,
        Some(dec!(48000)),
        "a buy trailing stop's anchor follows the price down"
    );
}

#[test]
fn reduce_only_cancelled_at_trigger_when_no_position() {
    let mut s = test_state();
    s.open_orders.push(Order {
        reduce_only: true,
        reserved_margin: Decimal::ZERO,
        ..resting("STOP-RO", Buy, OrderType::Stop, dec!(51000))
    });

    let result = s.reconcile(&marks(&[(xbt(), dec!(52000))], &[(xbt(), dec!(52000))]));
    assert!(result.fills.is_empty());
    assert!(s.open_orders.is_empty());
    assert!(cancelled_events(&s).next().is_some());
}

#[test]
fn funding_accrual_applies_when_rate_provided() {
    let mut s = test_state();
    let nine_hours_ago = Utc::now() - Duration::hours(9);
    s.positions.push(Position {
        last_funding_time: nine_hours_ago,
        ..position(xbt(), PositionSide::Long, dec!(50000))
    });

    let result = s.reconcile(&Marks {
        funding: prices(&[(xbt(), dec!(0.0001))]),
        ..Marks::default()
    });
    assert_eq!(result.funding.len(), 1);
    assert_eq!(result.funding[0].kind, HistoryKind::Funding);
    assert_eq!(
        result.funding[0].amount,
        -(dec!(50000) * dec!(0.0001)),
        "a long pays one interval at entry"
    );
    assert_eq!(
        s.positions[0].last_funding_time,
        nine_hours_ago + Duration::hours(8),
        "the hour past the interval carries over"
    );
}

#[test]
fn an_unpriced_position_accrues_no_funding_and_leaves_no_stamp() {
    let mut s = test_state();
    let nine_hours_ago = Utc::now() - Duration::hours(9);
    s.positions.push(Position {
        last_funding_time: nine_hours_ago,
        ..position(xbt(), PositionSide::Long, dec!(50000))
    });

    let result = s.reconcile(&Marks {
        funding: prices(&[(xbt(), dec!(0.0001))]),
        unpriced: [xbt()].into(),
        ..Marks::default()
    });
    assert!(result.funding.is_empty());
    assert_eq!(
        s.positions[0].last_funding_time, nine_hours_ago,
        "the clock waits"
    );
    assert_eq!(s.last_reconciled_at, None);
}

/// A ticker with no usable ask (left out, or a literal zero), with asks still
/// in the book.
fn quote_with_ask(ask: Option<Decimal>) -> Market {
    Market {
        ticker: Ticker {
            ask,
            ..quote(dec!(49900), dec!(50000)).ticker
        },
        book: OrderBook {
            asks: vec![level(dec!(50000), dec!(10))],
            bids: vec![level(dec!(49900), dec!(10))],
        },
    }
}

#[test]
fn an_ioc_or_fok_against_an_unpriced_touch_is_refused_not_filled_at_zero() {
    for (ask, order_type) in [None, Some(Decimal::ZERO)]
        .into_iter()
        .flat_map(|ask| [(ask, OrderType::Ioc), (ask, OrderType::Fok)])
    {
        let mut s = test_state();
        let req = OrderRequest {
            price: Some(dec!(50100)),
            ..order(Buy, order_type, Decimal::ONE)
        };
        assert!(
            matches!(
                s.place_unmarked(req, &quote_with_ask(ask)),
                Err(FuturesError::NoMarketPrice)
            ),
            "{order_type} at ask {ask:?}"
        );
        assert!(
            s.positions.is_empty(),
            "{order_type}: no position at price 0"
        );
    }
}

#[test]
fn a_post_only_against_an_unpriced_touch_is_refused_not_judged_crossing() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(40000)),
        ..order(Buy, OrderType::Post, Decimal::ONE)
    };
    assert!(matches!(
        s.place_unmarked(req, &quote_with_ask(None)),
        Err(FuturesError::NoMarketPrice)
    ));
}

#[test]
fn a_limit_whose_netted_position_closed_is_cancelled_when_unfunded() {
    // A 0.1 short at 10x holds 500 of the 600; the 0.1 buy limit nets
    // against it and reserves nothing.
    let mut s = account_with(dec!(600));
    let snap = quote(dec!(50000), dec!(50000));
    s.place_unmarked(order(Sell, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();
    s.place_unmarked(limit(Buy, dec!(0.1), dec!(49000)), &snap)
        .unwrap();
    assert_eq!(s.open_orders[0].reserved_margin, Decimal::ZERO);
    // Close the short, then spend the margin it freed elsewhere.
    s.place_unmarked(order(Buy, OrderType::Market, dec!(0.1)), &snap)
        .unwrap();
    let eth_short = OrderRequest {
        symbol: eth(),
        ..order(Sell, OrderType::Market, dec!(1.8))
    };
    s.place_unmarked(eth_short, &quote(dec!(3000), dec!(3000)))
        .unwrap();

    let prices_at = [(xbt(), dec!(48000)), (eth(), dec!(3000))];
    let result = s.reconcile(&marks(&prices_at, &prices_at));
    assert!(
        result.fills.is_empty(),
        "the limit would open an unfunded long"
    );
    assert!(s.open_orders.is_empty());
    assert!(cancelled_events(&s).any(|h| h.details.contains("insufficient margin")));
}

#[test]
fn reconcile_fills_marketable_limit_buy() {
    let mut s = test_state();
    s.place_unmarked(
        limit(Buy, Decimal::ONE, dec!(50500)),
        &quote(dec!(49000), dec!(51000)),
    )
    .unwrap();
    assert_eq!(s.open_orders.len(), 1);
    assert!(s.positions.is_empty());

    let result = reconcile_at(&mut s, dec!(50000));
    assert_eq!(result.fills.len(), 1, "a buy at 50500 >= last 50000 fills");
    assert_eq!(result.fills[0].kind, FillKind::LimitFill);
    assert!(s.open_orders.is_empty());
    assert_eq!(s.positions.len(), 1);
    assert_eq!(s.positions[0].entry_price, dec!(50500));
}

#[test]
fn reconcile_skips_non_marketable_limit() {
    let mut s = test_state();
    s.place_unmarked(
        limit(Buy, Decimal::ONE, dec!(45000)),
        &quote(dec!(49000), dec!(51000)),
    )
    .unwrap();

    let result = reconcile_at(&mut s, dec!(50000));
    assert!(result.fills.is_empty(), "a buy at 45000 < last 50000 rests");
    assert_eq!(s.open_orders.len(), 1);
}

#[test]
fn reconcile_fills_marketable_limit_sell() {
    let mut s = test_state();
    s.place_unmarked(
        limit(Sell, Decimal::ONE, dec!(49800)),
        &quote(dec!(49000), dec!(51000)),
    )
    .unwrap();

    let result = reconcile_at(&mut s, dec!(50000));
    assert_eq!(result.fills.len(), 1, "a sell at 49800 <= last 50000 fills");
    assert!(s.open_orders.is_empty());
    assert_eq!(s.positions.len(), 1);
}

#[test]
fn reconcile_limit_skips_zero_last_price() {
    let mut s = test_state();
    s.place_unmarked(
        limit(Buy, Decimal::ONE, dec!(55000)),
        &quote(dec!(49000), dec!(51000)),
    )
    .unwrap();

    let result = s.reconcile(&marks(&[(xbt(), Decimal::ZERO)], &[]));
    assert!(result.fills.is_empty(), "no positive price, no fill");
    assert_eq!(s.open_orders.len(), 1);
}

#[test]
fn a_post_only_amended_through_the_market_is_refused() {
    let snap = quote(dec!(49500), dec!(50500));
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(49000)),
        ..order(Buy, OrderType::Post, dec!(0.1))
    };
    let placed = s.place_unmarked(req, &snap).unwrap();
    let to = |price| OrderAmendRequest {
        price: Some(price),
        ..amend(&placed.order_id)
    };
    assert!(matches!(
        s.amend_order(to(dec!(50100)), Some(&snap), &Marks::default()),
        Err(FuturesError::PostOnlyWouldCross)
    ));
    assert_eq!(s.open_orders[0].price, Some(dec!(49000)), "left as it was");
    assert!(
        s.amend_order(to(dec!(49900)), Some(&snap), &Marks::default())
            .is_ok()
    );
}

#[test]
fn placement_and_amend_hold_a_post_only_to_one_rule() {
    let post = |price| OrderRequest {
        price: Some(price),
        ..order(Buy, OrderType::Post, dec!(0.1))
    };
    let last_at = |last| {
        let mut snap = quote(dec!(49500), dec!(50500));
        snap.ticker.last = Some(last);
        snap.ticker.mark = last;
        snap
    };
    // Inside the spread but through the last trade, which the next reconcile
    // fills against; then through the touch but under the last trade.
    for (snap, price) in [
        (last_at(dec!(50000)), dec!(50100)),
        (last_at(dec!(51000)), dec!(50600)),
    ] {
        let mut s = test_state();
        assert!(
            matches!(
                s.place_unmarked(post(price), &snap),
                Err(FuturesError::PostOnlyWouldCross)
            ),
            "placed at {price}"
        );
        let resting = s.place_unmarked(post(dec!(49000)), &snap).unwrap();
        let to = OrderAmendRequest {
            price: Some(price),
            ..amend(&resting.order_id)
        };
        assert!(
            matches!(
                s.amend_order(to, Some(&snap), &Marks::default()),
                Err(FuturesError::PostOnlyWouldCross)
            ),
            "amended to {price}"
        );
    }
}

#[test]
fn a_post_only_reprice_with_no_quote_is_refused() {
    let mut s = test_state();
    let placed = s
        .place_unmarked(
            OrderRequest {
                price: Some(dec!(49000)),
                ..order(Buy, OrderType::Post, dec!(0.1))
            },
            &quote(dec!(49500), dec!(50500)),
        )
        .unwrap();
    assert!(matches!(
        s.amend_unmarked(OrderAmendRequest {
            price: Some(dec!(60000)),
            ..amend(&placed.order_id)
        }),
        Err(FuturesError::UnpricedQuote(_))
    ));
}

#[test]
fn a_post_only_sell_amended_through_the_market_is_refused() {
    let mut s = test_state();
    let placed = s
        .place_unmarked(
            OrderRequest {
                price: Some(dec!(51000)),
                ..order(Sell, OrderType::Post, dec!(0.1))
            },
            &quote(dec!(49500), dec!(50500)),
        )
        .unwrap();
    assert!(matches!(
        s.amend_order(
            OrderAmendRequest {
                price: Some(dec!(49900)),
                ..amend(&placed.order_id)
            },
            Some(&quote(dec!(49500), dec!(50500))),
            &Marks::default()
        ),
        Err(FuturesError::PostOnlyWouldCross)
    ));
}

#[test]
fn a_resting_post_only_fills_like_a_limit_when_the_market_reaches_it() {
    let mut s = test_state();
    let req = OrderRequest {
        price: Some(dec!(49900)),
        ..order(Buy, OrderType::Post, Decimal::ONE)
    };
    s.place_unmarked(req, &quote(dec!(49000), dec!(51000)))
        .unwrap();
    assert_eq!(s.open_orders.len(), 1);

    let result = reconcile_at(&mut s, dec!(49800));
    assert_eq!(result.fills.len(), 1, "resting, it is a maker");
    assert_eq!(result.fills[0].price, dec!(49900));
    assert_eq!(result.fills[0].kind, FillKind::LimitFill);
    assert!(s.open_orders.is_empty());
    assert_eq!(cancelled_events(&s).count(), 0);
}

#[test]
fn index_trigger_uses_index_prices() {
    let mut s = test_state();
    let req = OrderRequest {
        trigger_signal: Some(TriggerSignal::Index),
        ..triggered(Buy, Decimal::ONE, OrderType::Stop, dec!(52000))
    };
    s.place_unmarked(req, &quote(dec!(49900), dec!(50000)))
        .unwrap();

    let at_index = |index| Marks {
        index: prices(&[(xbt(), index)]),
        ..marks(&[(xbt(), dec!(50000))], &[(xbt(), dec!(53000))])
    };
    let result = s.reconcile(&at_index(dec!(51000)));
    assert!(result.fills.is_empty(), "index 51000 < stop 52000");
    assert_eq!(s.open_orders.len(), 1);

    let result = s.reconcile(&at_index(dec!(53000)));
    assert_eq!(result.fills.len(), 1, "index 53000 >= stop 52000");
    assert!(s.open_orders.is_empty());
}

#[test]
fn trigger_price_filters_zero() {
    let zero = [(xbt(), Decimal::ZERO)];
    let all_zero = Marks {
        index: prices(&zero),
        ..marks(&zero, &zero)
    };
    for signal in [
        TriggerSignal::Mark,
        TriggerSignal::Last,
        TriggerSignal::Index,
    ] {
        assert_eq!(all_zero.trigger_price(signal, &xbt()), None, "{signal}");
    }
}
