use super::{DeviationUnit, OrderType, TriggerSignal};
use crate::futures::types::{ClientOrderId, Leverage, OrderId, Perpetual};
use kraken_core::OrderSide;
use rust_decimal::Decimal;

/// A futures paper order, shaped like `kraken_sdk::OrderRequest`: the side
/// rides on the request, and every price is a flat optional field the engine
/// checks against the order type.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderRequest {
    pub side: OrderSide,
    pub symbol: Perpetual,
    pub size: Decimal,
    pub order_type: OrderType,
    pub price: Option<Decimal>,
    pub stop_price: Option<Decimal>,
    pub trigger_signal: Option<TriggerSignal>,
    pub client_order_id: Option<ClientOrderId>,
    pub reduce_only: bool,
    /// `None` takes the symbol's preference.
    pub leverage: Option<Leverage>,
    pub trailing_stop_max_deviation: Option<Decimal>,
    pub trailing_stop_deviation_unit: Option<DeviationUnit>,
}

impl OrderRequest {
    /// Every optional field unset; fill the rest with struct-update syntax.
    pub fn new(side: OrderSide, symbol: Perpetual, order_type: OrderType, size: Decimal) -> Self {
        Self {
            side,
            symbol,
            size,
            order_type,
            price: None,
            stop_price: None,
            trigger_signal: None,
            client_order_id: None,
            reduce_only: false,
            leverage: None,
            trailing_stop_max_deviation: None,
            trailing_stop_deviation_unit: None,
        }
    }
}

/// Changes to one resting order; `None` keeps the current value.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderAmendRequest {
    pub order_id: OrderId,
    pub size: Option<Decimal>,
    pub price: Option<Decimal>,
    pub stop_price: Option<Decimal>,
}

/// Which resting order to cancel: by the engine's id or the caller's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelRequest {
    ById(OrderId),
    ByClientId(ClientOrderId),
}
