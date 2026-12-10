//! What the account's positions and resting orders tie up, and what is free.

use super::{MarginAccount, Order};
use crate::futures::{
    FuturesError, Result,
    trade::OrderRequest,
    types::{Leverage, Perpetual, PositionSide},
};
use kraken_core::OrderSide;
use rust_decimal::Decimal;
use std::collections::HashMap;

/// When an order's margin is taken, which sets the leverage it counts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarginFor {
    /// A fill now merges into a same-side position at that position's leverage.
    Fill,
    /// A resting order may fill after that position closes, at its own
    /// leverage, so it holds enough for either: the lower of the two.
    Reserve,
}

impl MarginAccount {
    pub(crate) fn position_margin(&self) -> Decimal {
        self.positions.iter().map(|p| p.margin()).sum()
    }

    pub(crate) fn reserved_order_margin(&self) -> Decimal {
        self.open_orders.iter().map(|o| o.reserved_margin).sum()
    }

    pub(crate) fn used_margin(&self) -> Decimal {
        self.position_margin() + self.reserved_order_margin()
    }

    /// Positions without a mark are valued at entry, so they add nothing.
    pub(crate) fn unrealized_pnl(&self, marks: &HashMap<Perpetual, Decimal>) -> Decimal {
        self.positions
            .iter()
            .map(|p| p.unrealized_pnl(marks.get(&p.symbol).copied().unwrap_or(p.entry_price)))
            .sum()
    }

    pub(crate) fn available_margin(&self, marks: &HashMap<Perpetual, Decimal>) -> Decimal {
        self.free_margin(marks).max(Decimal::ZERO)
    }

    /// [`Self::available_margin`] before the clamp: negative when
    /// under-margined.
    fn free_margin(&self, marks: &HashMap<Perpetual, Decimal>) -> Decimal {
        self.collateral + self.unrealized_pnl(marks) - self.used_margin()
    }

    /// The order's own leverage, else the symbol's preference.
    pub(super) fn resolve_leverage(&self, req: &OrderRequest) -> Result<Leverage> {
        req.leverage
            .or_else(|| self.leverage_preferences.get(&req.symbol).copied())
            .ok_or_else(|| FuturesError::LeverageUnset {
                symbol: req.symbol.clone(),
            })
    }

    /// The margin `size` of the order newly ties up; reduce-only ties up none.
    pub(super) fn order_margin(
        &self,
        req: &OrderRequest,
        size: Decimal,
        price: Decimal,
        leverage: Leverage,
        purpose: MarginFor,
    ) -> Decimal {
        if req.reduce_only {
            return Decimal::ZERO;
        }
        self.net_exposure_margin(&req.symbol, req.side, size, price, leverage, purpose)
    }

    /// Margin for the part of a fill an opposite position does not absorb, at
    /// the leverage `purpose` sets against a same-side position.
    pub(super) fn net_exposure_margin(
        &self,
        symbol: &Perpetual,
        side: OrderSide,
        size: Decimal,
        price: Decimal,
        leverage: Leverage,
        purpose: MarginFor,
    ) -> Decimal {
        let held = PositionSide::from(side);
        let opposite_size = self
            .position(symbol, held.opposite())
            .map_or(Decimal::ZERO, |p| p.size);
        let leverage = match (self.position(symbol, held), purpose) {
            (None, _) => leverage,
            (Some(p), MarginFor::Fill) => p.leverage,
            (Some(p), MarginFor::Reserve) => p.leverage.min(leverage),
        };
        let net_new_exposure = (size - opposite_size).max(Decimal::ZERO);
        net_new_exposure * price / leverage.get()
    }

    pub(super) fn check_margin(
        &self,
        required: Decimal,
        marks: &HashMap<Perpetual, Decimal>,
    ) -> Result<()> {
        if required <= Decimal::ZERO {
            return Ok(());
        }
        let available = self.available_margin(marks);
        if available < required {
            return Err(FuturesError::InsufficientMargin {
                required,
                available,
            });
        }
        Ok(())
    }

    /// Rejects a resting order whose netted reserve went stale: a fill since
    /// placement shrank the position it netted against. Call it after the
    /// order left `open_orders`, so its own reserve counts as available.
    pub(super) fn check_stale_reserve(
        &self,
        order: &Order,
        marks: &HashMap<Perpetual, Decimal>,
    ) -> Result<()> {
        // Priced as at placement, so a gap past the stop never cancels a
        // covered order.
        let reserved_at = order.price.or(order.stop_price).unwrap_or(Decimal::ZERO);
        let needed = self.net_exposure_margin(
            &order.symbol,
            order.side,
            order.size,
            reserved_at,
            order.leverage,
            MarginFor::Fill,
        );
        if needed <= order.reserved_margin {
            return Ok(());
        }
        // The fill closes the opposite position first, which frees its margin.
        let reducible = PositionSide::from(order.side).opposite();
        let freed = self
            .position(&order.symbol, reducible)
            .map_or(Decimal::ZERO, |p| {
                order.size.min(p.size) * p.entry_price / p.leverage.get()
            });
        let available = self.free_margin(marks) + freed;
        if available < needed {
            return Err(FuturesError::InsufficientMargin {
                required: needed,
                available,
            });
        }
        Ok(())
    }
}
