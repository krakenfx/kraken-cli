//! The CLI's domain types, under kraken-api-sdk's names and paths so the CLI
//! can move onto the SDK by swapping imports: the order ids, asset codes and
//! trading pairs of `kraken_sdk::types` at the root, and the spot trade
//! requests of `kraken_sdk::api::trade` in [`trade`].
//!
//! What the SDK lacks and the CLI needs sits beside its shapes: the strict
//! [`amount`] grammar and [`trade::Price`]'s `FromStr`, serde for batch files,
//! the [`trade::TxIds`] a cancel names, the [`trade::CancelOrderBatchRequest`]
//! that also cancels by txid and userref, the order-type [`trade::rules`] the
//! WS and paper orders reuse, [`VenuePair`], which reads Kraken's pair
//! spellings (`XBTUSD`) offline, [`Legs`], which says what an order on either
//! side spends and acquires, and the [`futures`] contract symbols and trigger
//! vocabulary.
//!
//! Only the error enums keep the SDK's `#[non_exhaustive]`. The CLI maps every
//! request field and enum variant onto kraken-rest, and an exhaustive match
//! there is what stops a new one being dropped from a real order.
//!
//! Layer 0: pure data, with no I/O and no async runtime.

#![warn(missing_debug_implementations)]
// Tests assert with unwrap/panic by design; the workspace lints deny them elsewhere.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod amount;
mod asset;
mod error;
pub mod futures;
mod ids;
mod legs;
pub mod level3;
mod pair;
mod pair_name;
mod symbol;
pub mod time;
pub mod trade;
mod venue_pair;

pub use amount::{Amount, PositiveAmount};
pub use asset::{AssetCode, current_code, is_tokenized_key, normalise_asset, normalise_slash_pair};
pub use error::{AmountError, ClOrdIdError, SymbolError};
pub use ids::{ClOrdId, OrderId, OrderReply, TxId};
pub use legs::{Booking, Legs};
pub use pair::Pair;
pub use pair_name::PairName;
pub use symbol::Symbol;
pub use venue_pair::VenuePair;
