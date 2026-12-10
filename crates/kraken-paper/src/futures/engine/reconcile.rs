//! Bringing the account up to the market: fill marketable limits, fire
//! triggers, liquidate breached positions, and accrue funding.

use super::{
    Fill, FillKind, HistoryEvent, HistoryKind, MarginAccount, Order, netting::Execution,
    pricing::realized_pnl,
};
use crate::{
    FillId, crosses,
    futures::{
        DEFAULT_MAINTENANCE_MARGIN_RATE, FUNDING_INTERVAL_HOURS, FuturesError, Result,
        market::Marks,
        trade::{OrderType, TriggerSignal},
        types::{OrderId, PositionSide},
    },
};
use chrono::{Duration, Utc};
use kraken_core::OrderSide;
use rust_decimal::Decimal;

/// What one reconcile did to the account.
#[derive(Debug, Default)]
pub(crate) struct Reconciliation {
    pub(crate) fills: Vec<Fill>,
    pub(crate) liquidations: Vec<Fill>,
    pub(crate) funding: Vec<HistoryEvent>,
}

impl MarginAccount {
    pub(crate) fn reconcile(&mut self, marks: &Marks) -> Reconciliation {
        let mut done = Reconciliation::default();
        self.fill_marketable_limits(marks, &mut done.fills);
        self.fire_triggers(marks, &mut done.fills);
        self.liquidate_breached(marks, &mut done.liquidations);
        self.accrue_funding(marks, &mut done.funding);
        let now = Utc::now();
        // Stamped only when every symbol was priced: an unpriced one was not
        // checked for fills, triggers or liquidation.
        if marks.unpriced.is_empty() {
            self.last_reconciled_at = Some(now);
        }
        self.updated_at = now;
        done
    }

    /// A post-only fills here too: placement and amend refuse one that would
    /// cross, so resting it is a maker, which the market reaching it fills.
    fn fill_marketable_limits(&mut self, marks: &Marks, fills: &mut Vec<Fill>) {
        let mut marketable: Vec<(usize, Decimal)> = self
            .open_orders
            .iter()
            .enumerate()
            .filter(|(_, o)| matches!(o.order_type, OrderType::Limit | OrderType::Post))
            .filter_map(|(i, o)| {
                let limit = o.price.filter(|&p| p > Decimal::ZERO)?;
                let last = marks.last_or_mark(&o.symbol)?;
                crosses(o.side, limit, last).then_some((i, limit))
            })
            .collect();
        marketable.sort_unstable_by_key(|&(i, _)| std::cmp::Reverse(i));

        for (idx, price) in marketable {
            let order = self.open_orders.remove(idx);
            fills.extend(self.fill_resting(order, price, FillPoint::Limit, marks));
        }
    }

    fn fire_triggers(&mut self, marks: &Marks, fills: &mut Vec<Fill>) {
        self.trail_anchors(marks);

        let mut fired: Vec<usize> = self
            .open_orders
            .iter()
            .enumerate()
            .filter(|(_, o)| {
                marks
                    .trigger_price(signal_of(o), &o.symbol)
                    .is_some_and(|p| has_fired(o, p))
            })
            .map(|(i, _)| i)
            .collect();
        fired.sort_unstable_by(|a, b| b.cmp(a));

        for idx in fired {
            let order = self.open_orders.remove(idx);
            let fill_price = order
                .price
                .filter(|&p| p > Decimal::ZERO)
                .or_else(|| marks.trigger_price(signal_of(&order), &order.symbol));
            let Some(fill_price) = fill_price else {
                self.open_orders.push(order);
                continue;
            };
            fills.extend(self.fill_resting(order, fill_price, FillPoint::Trigger, marks));
        }
    }

    /// Fills what [`Self::fillable_size`] allows of an order already out of
    /// the book, and records in the history whatever it does not fill.
    fn fill_resting(
        &mut self,
        order: Order,
        price: Decimal,
        point: FillPoint,
        marks: &Marks,
    ) -> Option<Fill> {
        let size = match self.fillable_size(&order, marks) {
            Ok(size) => size,
            Err(error) => {
                self.cancel_at_reconcile(&order, point.refusal(&order, &error));
                return None;
            }
        };
        if size < order.size {
            self.cancel_at_reconcile(
                &order,
                format!(
                    "Reduce-only order {} filled {size:.8} of {:.8}: the rest had no position to \
                     reduce",
                    order.id, order.size
                ),
            );
        }
        Some(self.book(execution_of(order, size, price, point.kind())))
    }

    fn trail_anchors(&mut self, marks: &Marks) {
        for order in &mut self.open_orders {
            if order.order_type != OrderType::TrailingStop {
                continue;
            }
            if let Some(current) = marks.trigger_price(signal_of(order), &order.symbol) {
                order.trail(current);
            }
        }
    }

    fn liquidate_breached(&mut self, marks: &Marks, liquidations: &mut Vec<Fill>) {
        let mut breached: Vec<(usize, Decimal)> = self
            .positions
            .iter()
            .enumerate()
            .filter_map(|(i, pos)| {
                let mark = marks
                    .mark
                    .get(&pos.symbol)
                    .copied()
                    .filter(|&p| p > Decimal::ZERO)?;
                let liquidation = pos.liquidation_price(DEFAULT_MAINTENANCE_MARGIN_RATE);
                let is_breached = match pos.side {
                    PositionSide::Long => mark <= liquidation,
                    PositionSide::Short => mark >= liquidation,
                };
                is_breached.then_some((i, mark))
            })
            .collect();
        breached.sort_unstable_by_key(|&(i, _)| std::cmp::Reverse(i));

        for (idx, mark) in breached {
            let pos = self.positions.remove(idx);
            let pnl = realized_pnl(pos.side, pos.entry_price, mark, pos.size);
            self.collateral += pnl;
            let id = self.mint::<FillId>();
            let fill = Fill {
                order_id: OrderId::from(format!("LIQ-{id}")),
                id,
                symbol: pos.symbol.clone(),
                side: pos.side.closing_side(),
                size: pos.size,
                price: mark,
                fee: Decimal::ZERO,
                realized_pnl: Some(pnl),
                kind: FillKind::Liquidation,
                client_order_id: None,
                filled_at: Utc::now(),
            };
            self.fills.push(fill.clone());
            liquidations.push(fill);
            self.record_history(
                HistoryKind::Liquidation,
                Some(&pos.symbol),
                pnl,
                format!(
                    "Liquidated {:.8} {} {} at {mark:.2}",
                    pos.size, pos.side, pos.symbol
                ),
            );
        }
    }

    /// Whole intervals since the last accrual, so accrual never runs ahead of
    /// the venue's schedule; the clock moves by those alone, so a part
    /// interval carries over to the next pass.
    fn accrue_funding(&mut self, marks: &Marks, events: &mut Vec<HistoryEvent>) {
        let now = Utc::now();
        let mut accrued = Vec::new();
        for pos in &mut self.positions {
            // An unpriced position would accrue at its entry price and restart
            // its clock; skipped, it catches up on the next priced pass.
            if marks.unpriced.contains(&pos.symbol) {
                continue;
            }
            let Some(&rate) = marks.funding.get(&pos.symbol) else {
                continue;
            };
            let intervals = (now - pos.last_funding_time).num_hours() / FUNDING_INTERVAL_HOURS;
            if intervals <= 0 {
                continue;
            }
            let mark = marks
                .mark
                .get(&pos.symbol)
                .copied()
                .filter(|&m| m > Decimal::ZERO)
                .unwrap_or(pos.entry_price);
            let notional = pos.size * mark;
            let total = notional * rate * Decimal::from(intervals);
            // Longs pay a positive rate; shorts receive it.
            let amount = match pos.side {
                PositionSide::Long => -total,
                PositionSide::Short => total,
            };
            pos.unrealized_funding += amount;
            pos.last_funding_time += Duration::hours(intervals * FUNDING_INTERVAL_HOURS);
            pos.updated_at = now;
            accrued.push((
                pos.symbol.clone(),
                amount,
                format!("{intervals} interval(s) at rate {rate:.6}, notional {notional:.2}"),
            ));
        }
        for (symbol, amount, details) in accrued {
            self.collateral += amount;
            self.record_history(HistoryKind::Funding, Some(&symbol), amount, details);
            if let Some(event) = self.history.last() {
                events.push(event.clone());
            }
        }
    }

    /// How much of a resting order fills now: a reduce-only one at most the
    /// position left, so a partial close keeps the rest protected; any other
    /// in whole, if the margin its netted reserve assumed still holds.
    fn fillable_size(&self, order: &Order, marks: &Marks) -> Result<Decimal> {
        if !order.reduce_only {
            self.check_stale_reserve(order, &marks.mark)?;
            return Ok(order.size);
        }
        let reducible = PositionSide::from(order.side).opposite();
        self.position(&order.symbol, reducible)
            .map(|p| order.size.min(p.size))
            .ok_or(FuturesError::NothingToReduce)
    }

    fn cancel_at_reconcile(&mut self, order: &Order, details: String) {
        self.record_history(
            HistoryKind::OrderCancelled,
            Some(&order.symbol),
            Decimal::ZERO,
            details,
        );
    }
}

/// What brought a resting order to fill; it names the order in the history.
#[derive(Debug, Clone, Copy)]
enum FillPoint {
    /// A limit or post-only the market reached.
    Limit,
    /// A stop, take-profit or trailing stop that fired.
    Trigger,
}

impl FillPoint {
    fn kind(self) -> FillKind {
        match self {
            Self::Limit => FillKind::LimitFill,
            Self::Trigger => FillKind::Triggered,
        }
    }

    fn refusal(self, order: &Order, error: &FuturesError) -> String {
        let id = &order.id;
        match (self, error) {
            (Self::Limit, FuturesError::NothingToReduce) => {
                format!("Reduce-only limit {id} cancelled: no reducible position")
            }
            (Self::Limit, error) => format!("Limit {id} cancelled at fill: {error}"),
            (Self::Trigger, FuturesError::NothingToReduce) => {
                format!("Reduce-only order {id} cancelled at trigger: no reducible position")
            }
            (Self::Trigger, error) => format!("Order {id} cancelled at trigger: {error}"),
        }
    }
}

fn signal_of(order: &Order) -> TriggerSignal {
    order.trigger_signal.unwrap_or(TriggerSignal::Last)
}

/// Whether a triggered order's condition holds at `price`.
fn has_fired(order: &Order, price: Decimal) -> bool {
    let stop_reached = |above: bool| {
        order
            .stop_price
            .is_some_and(|stop| if above { price >= stop } else { price <= stop })
    };
    match (order.order_type, order.side) {
        (OrderType::Stop | OrderType::TrailingStop, OrderSide::Buy)
        | (OrderType::TakeProfit, OrderSide::Sell) => stop_reached(true),
        (OrderType::Stop | OrderType::TrailingStop, OrderSide::Sell)
        | (OrderType::TakeProfit, OrderSide::Buy) => stop_reached(false),
        _ => false,
    }
}

fn execution_of(order: Order, size: Decimal, price: Decimal, kind: FillKind) -> Execution {
    Execution {
        order_id: order.id,
        symbol: order.symbol,
        side: order.side,
        size,
        price,
        client_order_id: order.client_order_id,
        kind,
        leverage: order.leverage,
    }
}
