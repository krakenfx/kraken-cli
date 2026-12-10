//! Pure price arithmetic the account's rules share.

use crate::futures::{market::BookLevel, trade::DeviationUnit, types::PositionSide};
use kraken_core::OrderSide;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

pub(super) fn realized_pnl(
    side: PositionSide,
    entry: Decimal,
    exit: Decimal,
    size: Decimal,
) -> Decimal {
    match side {
        PositionSide::Long => (exit - entry) * size,
        PositionSide::Short => (entry - exit) * size,
    }
}

/// How much of `max_size` a taker on `side` can fill within `limit_price`,
/// walking the contra levels best first.
pub(super) fn executable_depth(
    levels: &[BookLevel],
    side: OrderSide,
    limit_price: Decimal,
    max_size: Decimal,
) -> Decimal {
    let mut filled = Decimal::ZERO;
    for level in levels {
        if level.price <= Decimal::ZERO || level.size < Decimal::ZERO {
            continue;
        }
        let acceptable = match side {
            OrderSide::Buy => level.price <= limit_price,
            OrderSide::Sell => level.price >= limit_price,
        };
        if !acceptable {
            break;
        }
        filled += level.size;
        if filled >= max_size {
            return max_size;
        }
    }
    filled.min(max_size)
}

/// The price a trailing stop fires at: `max_deviation` back from its anchor.
pub(super) fn trailing_stop_price(
    side: OrderSide,
    anchor: Decimal,
    max_deviation: Decimal,
    unit: DeviationUnit,
) -> Decimal {
    let offset = match unit {
        DeviationUnit::QuoteCurrency => max_deviation,
        DeviationUnit::Percent => anchor * max_deviation / dec!(100),
    };
    match side {
        OrderSide::Buy => anchor + offset,
        OrderSide::Sell => anchor - offset,
    }
}
