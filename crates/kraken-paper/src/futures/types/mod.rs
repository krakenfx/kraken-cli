//! Value objects every futures namespace shares.

mod ids;
mod leverage;
mod side;

pub use crate::OrderId;
pub use ids::ClientOrderId;
pub use kraken_types::futures::{Perpetual, SymbolError};
pub use leverage::{Leverage, LeverageOutOfRange};
pub use side::PositionSide;
