//! The futures paper-trading engine: a margin account in one collateral
//! currency, with leveraged positions, liquidation and funding.
//!
//! [`FuturesPaper`] is the whole surface: `trade()` places and cancels,
//! `account()` reads. It prices the account through the one port a host
//! implements, [`MarketFeed`](market::MarketFeed).

pub mod account;
mod client;
mod engine;
mod error;
pub mod market;
mod snapshot;
mod store;
#[cfg(test)]
mod tests;
pub mod trade;
pub mod types;

pub use client::FuturesPaper;
pub use engine::{Fill, FillKind, HistoryEvent, HistoryKind, Order, OrderStatus, Position};
pub use error::{Error, FuturesError, Result};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
pub use store::StateFile;

/// Maintenance margin as a fraction of notional; it sets the liquidation price.
pub(crate) const DEFAULT_MAINTENANCE_MARGIN_RATE: Decimal = dec!(0.02);
const FUNDING_INTERVAL_HOURS: i64 = 8;
