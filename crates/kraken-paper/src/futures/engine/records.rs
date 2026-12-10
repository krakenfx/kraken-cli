//! What the account persists. Every `Decimal` is stored as an exact string, so
//! the state file's digits never depend on the workspace's serde features.

use crate::{
    EventId, FillId,
    futures::{
        trade::{DeviationUnit, OrderType, TriggerSignal},
        types::{ClientOrderId, Leverage, OrderId, Perpetual, PositionSide},
    },
};
use chrono::{DateTime, Utc};
use kraken_core::OrderSide;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Where an order ended up when it was placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum OrderStatus {
    Open,
    Filled,
    PartiallyFilled,
    Cancelled,
    Rejected,
}

/// A resting order: a limit waiting for its price, or a trigger waiting for
/// its condition. Filled and cancelled orders leave the book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub id: OrderId,
    pub symbol: Perpetual,
    pub side: OrderSide,
    #[serde(with = "rust_decimal::serde::str")]
    pub size: Decimal,
    pub order_type: OrderType,
    #[serde(with = "rust_decimal::serde::str_option")]
    pub price: Option<Decimal>,
    #[serde(with = "rust_decimal::serde::str_option")]
    pub stop_price: Option<Decimal>,
    pub trigger_signal: Option<TriggerSignal>,
    pub client_order_id: Option<ClientOrderId>,
    pub reduce_only: bool,
    pub leverage: Leverage,
    #[serde(with = "rust_decimal::serde::str")]
    pub reserved_margin: Decimal,
    #[serde(with = "rust_decimal::serde::str_option")]
    pub trailing_stop_max_deviation: Option<Decimal>,
    pub trailing_stop_deviation_unit: Option<DeviationUnit>,
    /// The best price a trailing stop has seen; `stop_price` trails it.
    #[serde(with = "rust_decimal::serde::str_option")]
    pub trailing_anchor: Option<Decimal>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub symbol: Perpetual,
    pub side: PositionSide,
    #[serde(with = "rust_decimal::serde::str")]
    pub size: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub entry_price: Decimal,
    pub leverage: Leverage,
    #[serde(with = "rust_decimal::serde::str")]
    pub unrealized_funding: Decimal,
    pub last_funding_time: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Order {
    /// A trailing stop's anchor follows `price` while it moves favourably,
    /// and its stop price and reserve follow the anchor.
    pub(crate) fn trail(&mut self, price: Decimal) {
        let (Some(anchor), Some(max_deviation)) =
            (self.trailing_anchor, self.trailing_stop_max_deviation)
        else {
            return;
        };
        let anchor = match self.side {
            OrderSide::Buy => anchor.min(price),
            OrderSide::Sell => anchor.max(price),
        };
        let unit = self.trailing_stop_deviation_unit.unwrap_or_default();
        let stop = super::pricing::trailing_stop_price(self.side, anchor, max_deviation, unit);
        self.trailing_anchor = Some(anchor);
        if self.stop_price == Some(stop) {
            return;
        }
        // Margin is linear in price: rescaling keeps the placement netting
        // that the stale-reserve check compares a fill against.
        if let Some(old) = self.stop_price.filter(|&old| old > Decimal::ZERO) {
            // A saved deviation of 100% or more puts a sell stop below zero.
            self.reserved_margin = (self.reserved_margin * stop / old).max(Decimal::ZERO);
        }
        self.stop_price = Some(stop);
    }
}

impl Position {
    /// Margin held at entry: notional over leverage.
    pub(crate) fn margin(&self) -> Decimal {
        self.size * self.entry_price / self.leverage.get()
    }

    /// What closing at `mark` would realize.
    pub(crate) fn unrealized_pnl(&self, mark: Decimal) -> Decimal {
        super::pricing::realized_pnl(self.side, self.entry_price, mark, self.size)
    }

    pub(crate) fn liquidation_price(&self, maintenance_margin_rate: Decimal) -> Decimal {
        let initial_margin_rate = Decimal::ONE / self.leverage.get();
        match self.side {
            PositionSide::Long => {
                self.entry_price * (Decimal::ONE - initial_margin_rate + maintenance_margin_rate)
            }
            PositionSide::Short => {
                self.entry_price * (Decimal::ONE + initial_margin_rate - maintenance_margin_rate)
            }
        }
    }
}

/// How a fill came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum FillKind {
    Market,
    Ioc,
    Fok,
    LimitFill,
    Triggered,
    Liquidation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub id: FillId,
    pub order_id: OrderId,
    pub symbol: Perpetual,
    pub side: OrderSide,
    #[serde(with = "rust_decimal::serde::str")]
    pub size: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub price: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub fee: Decimal,
    /// Set when the fill closed part of a position.
    #[serde(with = "rust_decimal::serde::str_option")]
    pub realized_pnl: Option<Decimal>,
    pub kind: FillKind,
    pub client_order_id: Option<ClientOrderId>,
    pub filled_at: DateTime<Utc>,
}

/// What an account history entry records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum HistoryKind {
    RealizedPnl,
    OrderCancelled,
    Liquidation,
    Funding,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEvent {
    pub id: EventId,
    pub kind: HistoryKind,
    pub symbol: Option<Perpetual>,
    /// The collateral change it made; zero for a cancellation.
    #[serde(with = "rust_decimal::serde::str")]
    pub amount: Decimal,
    pub details: String,
    pub timestamp: DateTime<Utc>,
}
