#![doc = include_str!("../README.md")]

pub mod futures;
mod shared;
pub mod spot;

pub use kraken_core::OrderSide;
#[cfg(test)]
pub(crate) use shared::MAX_MONEY;
pub use shared::{
    Error, EventId, FillId, MoneyError, OrderId, Pnl, Quote, Rate, RateOutOfRange, validate_money,
};
pub(crate) use shared::{IdSequence, crosses, string_id, taker_side};
