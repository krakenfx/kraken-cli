//! Kraken spot fees as an agent reads them: the account's maker and taker rate
//! for a pair, its fee tier, and how far the next tier is.
//!
//! Layer 1: pure data, no I/O. A caller reads Kraken's `TradeVolume` reply,
//! builds [`PairRates`] and [`TierInputs`] from it, and [`FeeReport::assemble`]
//! joins them to the pairs the user asked for.

// Tests assert with unwrap/panic by design; the workspace lints deny them elsewhere.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod budget;
mod cost;
mod paid;
mod rate;
mod report;
mod tier;

pub use budget::{BudgetError, SpendQuote};
pub use cost::{CostRequest, Execution, Liquidity, OrderCost, PairTerms, TopOfBook};
pub use paid::{FeeDebit, FeeTotal, FillFees, FillVolume, OrderFees, PaidFees, ReceiptError};
pub use rate::{FeeRate, FeeSchedule};
pub use report::{
    Distance, FeeReport, FeesError, NextTier, NotReported, PairFees, PairRates, ReachedBy, Volume,
};
pub use tier::{Condition, Metric, Tier, TierInputs, TierSchedule};
