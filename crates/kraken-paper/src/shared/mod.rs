//! The vocabulary both paper engines are built from: money and rates, the top
//! of a book, ids, P&L, and the facade error.

mod error;
mod ids;
mod money;
mod pnl;
mod quote;
mod rate;

pub use error::Error;
pub use ids::{EventId, FillId};
pub(crate) use ids::{IdSequence, string_id};
pub use kraken_types::OrderId;
#[cfg(test)]
pub(crate) use money::MAX_MONEY;
pub use money::{MoneyError, validate_money};
pub use pnl::Pnl;
pub use quote::Quote;
pub(crate) use quote::{crosses, taker_side};
pub use rate::{Rate, RateOutOfRange};
