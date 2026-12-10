//! The spot trade requests of `kraken_sdk::api::trade`, under the SDK's names.

mod batch;
mod cancel;
mod cancel_batch;
mod close;
mod enums;
mod error;
mod order;
mod price;
mod reported;
pub mod rules;

pub use batch::{AddOrderBatchRequest, BatchOrderEntry};
pub use cancel::TxIds;
pub use cancel_batch::{CancelOrderBatchRequest, CancelTarget};
pub use close::{CloseOrderType, ConditionalClose};
pub use enums::{OFlag, OrderType, Side, StpType, TimeInForce, TriggerKind};
pub use error::{PriceError, TradeError, UnknownToken};
pub use order::{FillPrice, OrderRequest, ValidOrder};
pub use price::{Price, PriceUnit};
pub use reported::ReportedOrderType;
