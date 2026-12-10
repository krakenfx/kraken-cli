//! Placing one order against a quote: fill it now, rest it, or refuse it.

use super::{
    FillKind, MarginAccount, Order, OrderStatus,
    margin::MarginFor,
    netting::Execution,
    pricing::{executable_depth, trailing_stop_price},
};
use crate::{
    crosses,
    futures::{
        FuturesError, Result,
        market::{Market, Marks},
        trade::{OrderPlacement, OrderRequest, OrderType, PriceField, TriggerSignal},
        types::{Leverage, OrderId, Perpetual, PositionSide},
    },
    validate_money,
};
use chrono::Utc;
use kraken_core::OrderSide;
use kraken_types::futures::TrailingDeviation;
use rust_decimal::Decimal;

impl MarginAccount {
    /// Margin is checked at `marks`, the prices the account was reconciled
    /// at, so what `balance` shows as available is what an order may use.
    pub(crate) fn place_order(
        &mut self,
        req: OrderRequest,
        quote: &Market,
        marks: &Marks,
    ) -> Result<OrderPlacement> {
        validate_money(req.size, "size")?;
        refuse_trailing_prices(req.order_type, req.price, req.stop_price)?;
        if let Some(price) = req.price {
            validate_money(price, "price")?;
        }
        let leverage = self.resolve_leverage(&req)?;
        match req.order_type {
            OrderType::Market => self.place_market(&req, leverage, quote, marks),
            OrderType::Limit | OrderType::Post => self.place_resting(&req, leverage, quote, marks),
            OrderType::Ioc | OrderType::Fok => self.place_immediate(&req, leverage, quote, marks),
            OrderType::Stop | OrderType::TakeProfit | OrderType::TrailingStop => {
                self.place_triggered(&req, leverage, quote, marks)
            }
        }
    }

    fn place_market(
        &mut self,
        req: &OrderRequest,
        leverage: Leverage,
        quote: &Market,
        marks: &Marks,
    ) -> Result<OrderPlacement> {
        let fill_price = quote.touch(req.side)?;
        self.check_reduce_only(req)?;
        self.check_margin(
            self.order_margin(req, req.size, fill_price, leverage, MarginFor::Fill),
            &marks.mark,
        )?;
        Ok(self.fill_now(req, leverage, req.size, fill_price, FillKind::Market))
    }

    /// A limit, or a post-only that must not take liquidity on arrival.
    fn place_resting(
        &mut self,
        req: &OrderRequest,
        leverage: Leverage,
        quote: &Market,
        marks: &Marks,
    ) -> Result<OrderPlacement> {
        let price = required_price(req)?;
        let is_post = req.order_type == OrderType::Post;
        if is_post {
            check_post_only(req.side, price, quote)?;
        }
        self.check_reduce_only(req)?;
        let reserved = self.order_margin(req, req.size, price, leverage, MarginFor::Reserve);
        self.check_margin(reserved, &marks.mark)?;

        let order_id = self.mint::<OrderId>();
        self.open_orders.push(Order {
            price: Some(price),
            stop_price: None,
            trigger_signal: None,
            trailing_stop_max_deviation: None,
            trailing_stop_deviation_unit: None,
            trailing_anchor: None,
            ..self.resting_order(req, order_id.clone(), leverage, reserved)
        });
        self.updated_at = Utc::now();
        Ok(OrderPlacement {
            order_id,
            status: OrderStatus::Open,
            fills: Vec::new(),
            message: is_post.then(|| "Post-only order placed".into()),
        })
    }

    /// An IOC fills what the book holds within its price and cancels the
    /// rest; a FOK fills in whole or not at all.
    fn place_immediate(
        &mut self,
        req: &OrderRequest,
        leverage: Leverage,
        quote: &Market,
        marks: &Marks,
    ) -> Result<OrderPlacement> {
        let price = required_price(req)?;
        let fill_price = quote.touch_within(req.side, price)?;
        self.check_reduce_only(req)?;
        let executable = executable_depth(quote.contra_levels(req.side), req.side, price, req.size);
        let (size, kind) = if req.order_type == OrderType::Fok {
            if executable != req.size {
                return Ok(self.unfilled(
                    OrderStatus::Rejected,
                    format!(
                        "FOK: insufficient depth ({executable:.8} available, {:.8} required)",
                        req.size
                    ),
                ));
            }
            (req.size, FillKind::Fok)
        } else {
            if executable <= Decimal::ZERO {
                return Ok(self.unfilled(
                    OrderStatus::Cancelled,
                    "IOC: no executable depth at requested price".into(),
                ));
            }
            (executable, FillKind::Ioc)
        };
        self.check_margin(
            self.order_margin(req, size, fill_price, leverage, MarginFor::Fill),
            &marks.mark,
        )?;
        let mut placement = self.fill_now(req, leverage, size, fill_price, kind);
        if size < req.size {
            placement.status = OrderStatus::PartiallyFilled;
            placement.message = Some(format!(
                "IOC: partial fill {size:.8} of {:.8}, remainder cancelled",
                req.size
            ));
        }
        Ok(placement)
    }

    fn place_triggered(
        &mut self,
        req: &OrderRequest,
        leverage: Leverage,
        quote: &Market,
        marks: &Marks,
    ) -> Result<OrderPlacement> {
        let trigger = req.trigger_signal.unwrap_or(TriggerSignal::Last);
        let (stop_price, trailing) = if req.order_type == OrderType::TrailingStop {
            let start = TrailingStart::at_market(req, quote, trigger)?;
            (start.stop_price(req.side)?, Some(start))
        } else {
            let stop_price = req.stop_price.ok_or(FuturesError::StopPriceRequired {
                order_type: req.order_type,
            })?;
            validate_money(stop_price, "stop price")?;
            (stop_price, None)
        };
        self.check_reduce_only(req)?;

        // Same netting as limit orders and edits, so an edit never reprices it.
        let reserved_at = req.price.unwrap_or(stop_price);
        let reserved = self.order_margin(req, req.size, reserved_at, leverage, MarginFor::Reserve);
        self.check_margin(reserved, &marks.mark)?;

        let order_id = self.mint::<OrderId>();
        self.open_orders.push(Order {
            price: req.price,
            stop_price: Some(stop_price),
            trigger_signal: Some(trigger),
            trailing_stop_max_deviation: trailing.map(|t| t.deviation.amount()),
            trailing_stop_deviation_unit: trailing.map(|t| t.deviation.unit()),
            trailing_anchor: trailing.map(|t| t.anchor),
            ..self.resting_order(req, order_id.clone(), leverage, reserved)
        });
        self.updated_at = Utc::now();
        Ok(OrderPlacement {
            order_id,
            status: OrderStatus::Open,
            fills: Vec::new(),
            message: Some(format!(
                "{} order placed (trigger: {trigger})",
                req.order_type
            )),
        })
    }

    fn check_reduce_only(&self, req: &OrderRequest) -> Result<()> {
        if !req.reduce_only {
            return Ok(());
        }
        self.check_reducible(&req.symbol, req.side, req.size)
    }

    /// A reduce-only order of `size` needs an opposite position at least as
    /// large, at placement and at amend alike.
    pub(super) fn check_reducible(
        &self,
        symbol: &Perpetual,
        side: OrderSide,
        size: Decimal,
    ) -> Result<()> {
        let reducible = PositionSide::from(side).opposite();
        match self.position(symbol, reducible) {
            None => Err(FuturesError::NothingToReduce),
            Some(p) if p.size < size => Err(FuturesError::ReduceExceedsPosition {
                requested: size,
                position: p.size,
            }),
            Some(_) => Ok(()),
        }
    }

    fn fill_now(
        &mut self,
        req: &OrderRequest,
        leverage: Leverage,
        size: Decimal,
        price: Decimal,
        kind: FillKind,
    ) -> OrderPlacement {
        let order_id = self.mint::<OrderId>();
        let fill = self.book(Execution {
            order_id: order_id.clone(),
            symbol: req.symbol.clone(),
            side: req.side,
            size,
            price,
            client_order_id: req.client_order_id.clone(),
            kind,
            leverage,
        });
        self.updated_at = Utc::now();
        OrderPlacement {
            order_id,
            status: OrderStatus::Filled,
            fills: vec![fill],
            message: None,
        }
    }

    /// An IOC or FOK that found no depth still spends an id, so the caller
    /// can quote one back.
    fn unfilled(&mut self, status: OrderStatus, message: String) -> OrderPlacement {
        OrderPlacement {
            order_id: self.mint::<OrderId>(),
            status,
            fills: Vec::new(),
            message: Some(message),
        }
    }

    /// The fields every resting order shares; price fields are the caller's.
    fn resting_order(
        &self,
        req: &OrderRequest,
        id: OrderId,
        leverage: Leverage,
        reserved: Decimal,
    ) -> Order {
        let now = Utc::now();
        Order {
            id,
            symbol: req.symbol.clone(),
            side: req.side,
            size: req.size,
            order_type: req.order_type,
            price: None,
            stop_price: None,
            trigger_signal: None,
            client_order_id: req.client_order_id.clone(),
            reduce_only: req.reduce_only,
            leverage,
            reserved_margin: reserved.max(Decimal::ZERO),
            trailing_stop_max_deviation: None,
            trailing_stop_deviation_unit: None,
            trailing_anchor: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// The one post-only rule for placement and amend: refused if it meets the
/// touch, or the last trade (else the mark) the next reconcile would fill it
/// against at once.
pub(super) fn check_post_only(side: OrderSide, price: Decimal, quote: &Market) -> Result<()> {
    let takes_liquidity = crosses(side, price, quote.touch(side)?)
        || quote
            .last_or_mark()
            .is_some_and(|last| crosses(side, price, last));
    if takes_liquidity {
        return Err(FuturesError::PostOnlyWouldCross);
    }
    Ok(())
}

/// Live Kraken refuses both on a trailing stop, and its edit
/// (`cannotEditTriggerPriceOfTrailingStop`): the stop trails the market.
pub(super) fn refuse_trailing_prices(
    order_type: OrderType,
    price: Option<Decimal>,
    stop_price: Option<Decimal>,
) -> Result<()> {
    if order_type != OrderType::TrailingStop {
        return Ok(());
    }
    let field = match (price, stop_price) {
        (Some(_), _) => PriceField::Price,
        (None, Some(_)) => PriceField::StopPrice,
        (None, None) => return Ok(()),
    };
    Err(FuturesError::PriceNotAccepted { field, order_type })
}

/// Where a trailing stop starts: at the market, `deviation` from firing.
#[derive(Debug, Clone, Copy)]
struct TrailingStart {
    anchor: Decimal,
    deviation: TrailingDeviation,
}

impl TrailingStart {
    fn at_market(req: &OrderRequest, quote: &Market, trigger: TriggerSignal) -> Result<Self> {
        let max_deviation = req
            .trailing_stop_max_deviation
            .ok_or(FuturesError::DeviationRequired)?;
        validate_money(max_deviation, "trailing-stop maximum deviation")?;
        let deviation = TrailingDeviation::new(
            max_deviation,
            req.trailing_stop_deviation_unit.unwrap_or_default(),
        )?;
        // Marks cover only symbols already held or ordered; the quote has this one.
        let anchor =
            quote
                .ticker
                .trigger_price(trigger)
                .ok_or_else(|| FuturesError::UnpricedTrigger {
                    symbol: req.symbol.clone(),
                    signal: trigger,
                })?;
        Ok(Self { anchor, deviation })
    }

    /// Refused when a sell's deviation reaches zero: it would rest unmargined
    /// and never fire.
    fn stop_price(self, side: OrderSide) -> Result<Decimal> {
        let (max_deviation, unit) = (self.deviation.amount(), self.deviation.unit());
        let stop = trailing_stop_price(side, self.anchor, max_deviation, unit);
        if stop <= Decimal::ZERO {
            return Err(FuturesError::DeviationPastZero {
                max_deviation,
                unit,
                anchor: self.anchor,
            });
        }
        Ok(stop)
    }
}

fn required_price(req: &OrderRequest) -> Result<Decimal> {
    req.price.ok_or(FuturesError::PriceRequired {
        order_type: req.order_type,
    })
}
