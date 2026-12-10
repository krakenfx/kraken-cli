//! The event-sourced spot paper-trading engine: a cash account per asset.

pub mod account;
mod client;
mod engine;
mod error;
#[cfg(test)]
mod facade_tests;
mod fees;
#[cfg(test)]
mod fixtures;
mod quotes;
mod records;
mod valuation;

use crate::Rate;
pub use client::{
    AccountNamespace, History, Journal, OrderKind, OrderRequest, Placement, SpotPaper, Status,
    TradeNamespace,
};
pub use engine::PaperState;
pub use error::{Error, Result, SpotError};
pub use fees::FeeRates;
pub use quotes::{Quotes, SpotQuotes};
pub use records::{
    AccountEvent, CommandEntry, CommandOutcome, FillSource, OrderRejection, PaperConfig,
    PaperOrder, PaperOrderType, PaperTrade, UnknownOrderType, VenueSnapshot, WindowAnchor,
};
pub use valuation::{BALANCE_DUST, Valuation};

pub const DEFAULT_SLIPPAGE_RATE: Rate = Rate::ZERO;
