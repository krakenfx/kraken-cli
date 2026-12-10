//! The per-order rules. `validate_add_order` runs every one over an order,
//! single or in a batch; WS and paper orders reuse the type rules their own
//! fields share. The identifier conflict, the gates and the trailing guard are
//! the SDK's; the rest are the CLI's, stricter than the SDK, each its own check
//! so a move onto the SDK keeps them as a thin pre-check.

use super::{
    close::ConditionalClose,
    enums::{OrderType, TimeInForce, TriggerKind},
    error::TradeError,
    price::Price,
};
use rust_decimal::Decimal;

/// One order as the rules read it, whichever request holds it.
pub(crate) struct OrderShape<'a> {
    pub(crate) order_type: OrderType,
    pub(crate) volume: Decimal,
    pub(crate) price: Option<&'a Price>,
    pub(crate) price2: Option<&'a Price>,
    pub(crate) leverage: Option<u8>,
    pub(crate) reduce_only: Option<bool>,
    pub(crate) time_in_force: Option<TimeInForce>,
    pub(crate) trigger: Option<TriggerKind>,
    pub(crate) display_vol: Option<Decimal>,
    pub(crate) has_userref: bool,
    pub(crate) has_cl_ord_id: bool,
    pub(crate) conditional_close: Option<&'a ConditionalClose>,
}

/// The SDK's `validate_add_order`, then the CLI's stricter rules: the one list
/// a single order and a batch entry both run, so the two cannot drift.
pub(crate) fn validate_add_order(order: &OrderShape<'_>) -> Result<(), TradeError> {
    if order.has_userref && order.has_cl_ord_id {
        return Err(TradeError::ConflictingOrderIdentifiers);
    }
    validate_order_gates(
        order.order_type,
        order.leverage,
        order.reduce_only,
        order.time_in_force,
    )?;
    validate_trailing_offset(order.order_type, order.price)?;
    validate_trailing_price(order.order_type, order.price, order.price2)?;
    validate_close(order.conditional_close)?;
    validate_volume(order.volume, order.leverage)?;
    validate_market_price(order.order_type, order.price)?;
    validate_price(order.order_type, order.price)?;
    validate_price2(order.order_type, order.price2)?;
    validate_display_vol(order.order_type, order.display_vol)?;
    validate_trigger(order.order_type, order.trigger.is_some())
}

/// Order types that carry a limit price — the only ones FOK is valid on.
fn is_limit_price_bearing(order_type: OrderType) -> bool {
    matches!(
        order_type,
        OrderType::Limit
            | OrderType::Iceberg
            | OrderType::StopLossLimit
            | OrderType::TakeProfitLimit
            | OrderType::TrailingStopLimit
    )
}

/// Order types whose `price` is a trailing offset.
fn is_trailing(order_type: OrderType) -> bool {
    matches!(
        order_type,
        OrderType::TrailingStop | OrderType::TrailingStopLimit
    )
}

/// Order types whose `price2` is the limit leg.
fn takes_price2(order_type: OrderType) -> bool {
    matches!(
        order_type,
        OrderType::StopLossLimit | OrderType::TakeProfitLimit | OrderType::TrailingStopLimit
    )
}

/// Order types a price signal fires.
fn is_triggered(order_type: OrderType) -> bool {
    matches!(
        order_type,
        OrderType::StopLoss
            | OrderType::StopLossLimit
            | OrderType::TakeProfit
            | OrderType::TakeProfitLimit
            | OrderType::TrailingStop
            | OrderType::TrailingStopLimit
    )
}

/// The SDK's per-order field gates, without its WS-only `margin`.
fn validate_order_gates(
    order_type: OrderType,
    leverage: Option<u8>,
    reduce_only: Option<bool>,
    time_in_force: Option<TimeInForce>,
) -> Result<(), TradeError> {
    if order_type == OrderType::SettlePosition && leverage.is_none_or(|l| l == 0) {
        return Err(TradeError::SettlePositionRequiresLeverage);
    }
    if reduce_only == Some(true) && leverage.is_none_or(|l| l <= 1) {
        return Err(TradeError::ReduceOnlyRequiresLeverage);
    }
    if time_in_force == Some(TimeInForce::Fok) && !is_limit_price_bearing(order_type) {
        return Err(TradeError::invalid(
            "fill-or-kill (fok) time-in-force is only valid on limit order types (limit, iceberg, \
             stop-loss-limit, take-profit-limit, trailing-stop-limit)",
        ));
    }
    Ok(())
}

/// The SDK's trailing guard: trailing orders need a positive relative offset
/// (direction is automatic from side).
fn validate_trailing_price(
    order_type: OrderType,
    price: Option<&Price>,
    price2: Option<&Price>,
) -> Result<(), TradeError> {
    if !is_trailing(order_type) {
        return Ok(());
    }
    match price {
        Some(Price::Offset { value, .. }) if *value > Decimal::ZERO => {}
        Some(Price::Offset { .. }) => {
            return Err(TradeError::invalid(
                "trailing-stop price offset must be positive; direction is automatic from the \
                 order side",
            ));
        }
        Some(Price::Absolute(_)) => {
            return Err(TradeError::invalid(
                "trailing-stop price must be a relative offset, not an absolute price",
            ));
        }
        None => {
            return Err(TradeError::invalid(
                "trailing-stop requires a relative price offset",
            ));
        }
    }
    if order_type == OrderType::TrailingStopLimit && price2.is_none() {
        return Err(TradeError::invalid(
            "trailing-stop-limit requires a relative price2 (limit leg)",
        ));
    }
    if let Some(Price::Absolute(_)) = price2 {
        return Err(TradeError::invalid(
            "trailing-stop-limit price2 must be a relative offset, not an absolute price",
        ));
    }
    Ok(())
}

/// Not in the SDK, whose trailing guard refuses these shapes as free text only.
/// Kraken takes only a `+` offset on a trailing stop, on buy and on sell, and
/// sets the direction from the side (<https://docs.kraken.com/api/docs/rest-api/add-order>).
fn validate_trailing_offset(
    order_type: OrderType,
    price: Option<&Price>,
) -> Result<(), TradeError> {
    if !is_trailing(order_type) {
        return Ok(());
    }
    match price {
        Some(Price::Absolute(_)) => Err(TradeError::TrailingOffsetSign),
        Some(Price::Offset { value, .. }) if *value < Decimal::ZERO => {
            Err(TradeError::TrailingOffsetSign)
        }
        Some(Price::Offset { .. }) | None => Ok(()),
    }
}

/// The SDK runs the trailing guard over a close leg too; its `price2` is held
/// to the same types as an order's.
fn validate_close(close: Option<&ConditionalClose>) -> Result<(), TradeError> {
    close.map_or(Ok(()), |close| {
        let order_type = close.ordertype.to_order_type();
        validate_trailing_offset(order_type, Some(&close.price))?;
        validate_trailing_price(order_type, Some(&close.price), close.price2.as_ref())?;
        validate_price2(order_type, close.price2.as_ref())
    })
}

/// Kraken takes volume 0 only to close a margin position, "for closing margin
/// orders" (<https://docs.kraken.com/api/docs/rest-api/add-order>).
fn validate_volume(volume: Decimal, leverage: Option<u8>) -> Result<(), TradeError> {
    let closes_margin = volume.is_zero() && leverage.is_some_and(|l| l > 0);
    if volume > Decimal::ZERO || closes_margin {
        Ok(())
    } else {
        Err(TradeError::invalid(
            "`volume` must be greater than 0; only an order with leverage may send 0, to close a \
             margin position",
        ))
    }
}

/// Kraken fills a market order at the market and ignores a price, so one sent
/// along would be a figure the receipt shows and the venue never used.
pub fn validate_market_price(
    order_type: OrderType,
    price: Option<&Price>,
) -> Result<(), TradeError> {
    match (order_type, price) {
        (OrderType::Market, Some(_)) => Err(TradeError::invalid(
            "a market order takes no price; it fills at the market",
        )),
        _ => Ok(()),
    }
}

/// Every type but a market order is priced by its `price`.
fn validate_price(order_type: OrderType, price: Option<&Price>) -> Result<(), TradeError> {
    match (order_type, price) {
        (OrderType::Market, _) | (_, Some(_)) => Ok(()),
        (other, None) => Err(TradeError::invalid(format!(
            "{other} orders require a `price`"
        ))),
    }
}

/// `price2` is the limit leg of the two-price types, and only theirs.
fn validate_price2(order_type: OrderType, price2: Option<&Price>) -> Result<(), TradeError> {
    match (takes_price2(order_type), price2) {
        (true, None) => Err(TradeError::invalid(format!(
            "{order_type} orders require a `price2`"
        ))),
        (false, Some(_)) => Err(TradeError::invalid(
            "`price2` is only valid on stop-loss-limit, take-profit-limit and trailing-stop-limit \
             orders",
        )),
        _ => Ok(()),
    }
}

/// Kraken reads a display volume on an iceberg only; on any other type it would
/// be dropped from a real order.
pub fn validate_display_vol(
    order_type: OrderType,
    display_vol: Option<Decimal>,
) -> Result<(), TradeError> {
    match (order_type == OrderType::Iceberg, display_vol) {
        (true, None) => Err(TradeError::invalid(
            "iceberg orders require a display volume",
        )),
        (false, Some(_)) => Err(TradeError::invalid(
            "a display volume is only valid on iceberg orders",
        )),
        _ => Ok(()),
    }
}

/// A trigger (its signal on REST, its price on WS) fires the triggered types
/// only.
pub fn validate_trigger(order_type: OrderType, has_trigger: bool) -> Result<(), TradeError> {
    if has_trigger && !is_triggered(order_type) {
        return Err(TradeError::invalid(
            "a trigger is only valid on stop-loss, stop-loss-limit, take-profit, \
             take-profit-limit, trailing-stop and trailing-stop-limit orders",
        ));
    }
    Ok(())
}
