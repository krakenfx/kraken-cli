//! Changing the book of resting orders: amend, cancel, and batch placement.

use super::{
    HistoryKind, MarginAccount, Order, OrderStatus,
    margin::MarginFor,
    placement::{check_post_only, refuse_trailing_prices},
};
use crate::{
    futures::{
        FuturesError, Result,
        market::{Market, Marks},
        trade::{
            BatchOrderResult, BatchOutcome, CancelRequest, OrderAmendRequest, OrderRequest,
            OrderType,
        },
        types::{OrderId, Perpetual},
    },
    validate_money,
};
use chrono::Utc;
use rust_decimal::Decimal;
use std::collections::HashMap;

impl MarginAccount {
    /// The symbol an amend must be quoted on first, if any: only a
    /// post-only's new price meets the market.
    pub(crate) fn amend_quote_symbol(&self, req: &OrderAmendRequest) -> Result<Option<Perpetual>> {
        let order = self.open_order(&req.order_id)?;
        Ok(reprices_post_only(order, req).then(|| order.symbol.clone()))
    }

    /// Re-reserves margin at the amended size and price; refused when the
    /// increase does not fit what is available at `marks`. A post-only's new
    /// price is held to placement's rule against `quote`.
    pub(crate) fn amend_order(
        &mut self,
        req: OrderAmendRequest,
        quote: Option<&Market>,
        marks: &Marks,
    ) -> Result<Order> {
        let idx = self.open_order_index(&req.order_id)?;
        let order_type = self.open_orders[idx].order_type;
        refuse_trailing_prices(order_type, req.price, req.stop_price)?;
        for (value, what) in [
            (req.size, "size"),
            (req.price, "price"),
            (req.stop_price, "stop price"),
        ] {
            if let Some(value) = value {
                validate_money(value, what)?;
            }
        }

        let order = &self.open_orders[idx];
        if reprices_post_only(order, &req)
            && let Some(price) = req.price
        {
            let quote = quote.ok_or_else(|| FuturesError::UnpricedQuote(order.symbol.clone()))?;
            check_post_only(order.side, price, quote)?;
        }
        // Shrinking is always safe: reconcile fills at most what the position holds.
        if order.reduce_only
            && let Some(size) = req.size
            && size > order.size
        {
            self.check_reducible(&order.symbol, order.side, size)?;
        }
        let size = req.size.unwrap_or(order.size);
        let stop_price = req.stop_price.or(order.stop_price);
        let reserve_price = req
            .price
            .or(order.price)
            .or(stop_price)
            .unwrap_or(Decimal::ZERO);
        let reserved = if order.reduce_only {
            Decimal::ZERO
        } else {
            self.net_exposure_margin(
                &order.symbol,
                order.side,
                size,
                reserve_price,
                order.leverage,
                MarginFor::Reserve,
            )
        };
        let increase = reserved - order.reserved_margin;
        if increase > Decimal::ZERO {
            let available = self.available_margin(&marks.mark);
            if available < increase {
                return Err(FuturesError::InsufficientMargin {
                    required: increase,
                    available,
                });
            }
        }

        let now = Utc::now();
        let order = &mut self.open_orders[idx];
        order.size = size;
        if let Some(price) = req.price {
            order.price = Some(price);
        }
        if let Some(stop) = req.stop_price {
            order.stop_price = Some(stop);
        }
        order.reserved_margin = reserved;
        order.updated_at = now;
        let amended = order.clone();
        self.updated_at = now;
        Ok(amended)
    }

    pub(crate) fn cancel_order(&mut self, req: &CancelRequest) -> Result<Order> {
        let idx = match req {
            CancelRequest::ById(id) => self.open_order_index(id)?,
            CancelRequest::ByClientId(client_id) => self
                .open_orders
                .iter()
                .position(|o| o.client_order_id.as_ref() == Some(client_id))
                .ok_or_else(|| FuturesError::ClientOrderNotFound(client_id.clone()))?,
        };
        let order = self.open_orders.remove(idx);
        self.record_history(
            HistoryKind::OrderCancelled,
            Some(&order.symbol),
            Decimal::ZERO,
            format!("User cancelled order {}", order.id),
        );
        self.updated_at = Utc::now();
        Ok(order)
    }

    /// Cancels every resting order, or those whose symbol matches `filter`.
    pub(crate) fn cancel_all(&mut self, filter: Option<&str>) -> Vec<Order> {
        let (cancelled, remaining): (Vec<_>, Vec<_>) = self
            .open_orders
            .drain(..)
            .partition(|o| filter.is_none_or(|f| o.symbol.matches(f)));
        self.open_orders = remaining;
        for order in &cancelled {
            self.record_history(
                HistoryKind::OrderCancelled,
                Some(&order.symbol),
                Decimal::ZERO,
                format!("User cancelled order {} (cancel-all)", order.id),
            );
        }
        self.updated_at = Utc::now();
        cancelled
    }

    /// Places each row in turn, so later rows see earlier rows' margin.
    pub(crate) fn place_batch(
        &mut self,
        batch: Vec<OrderRequest>,
        quotes: &HashMap<Perpetual, Market>,
        marks: &Marks,
    ) -> Vec<BatchOrderResult> {
        batch
            .into_iter()
            .map(|req| {
                let symbol = req.symbol.clone();
                let outcome = match quotes.get(&symbol) {
                    None => BatchOutcome::NoMarketData,
                    Some(quote) => match self.place_order(req, quote, marks) {
                        Ok(placement) => match placement.status {
                            OrderStatus::Cancelled | OrderStatus::Rejected => {
                                BatchOutcome::Unfilled {
                                    order_id: placement.order_id,
                                    status: placement.status,
                                    message: placement.message,
                                }
                            }
                            OrderStatus::Open
                            | OrderStatus::Filled
                            | OrderStatus::PartiallyFilled => {
                                BatchOutcome::Placed(placement.order_id)
                            }
                        },
                        Err(err) => BatchOutcome::Rejected(err),
                    },
                };
                BatchOrderResult { symbol, outcome }
            })
            .collect()
    }

    pub(crate) fn open_order(&self, id: &OrderId) -> Result<&Order> {
        Ok(&self.open_orders[self.open_order_index(id)?])
    }

    fn open_order_index(&self, id: &OrderId) -> Result<usize> {
        self.open_orders
            .iter()
            .position(|o| &o.id == id)
            .ok_or_else(|| FuturesError::OrderNotFound(id.clone()))
    }
}

fn reprices_post_only(order: &Order, req: &OrderAmendRequest) -> bool {
    order.order_type == OrderType::Post && req.price.is_some()
}
