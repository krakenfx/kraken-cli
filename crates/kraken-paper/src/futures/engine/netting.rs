//! Booking a taker execution: net it against the opposite position, extend
//! the same-side one, or open a new one.

use super::{Fill, FillKind, HistoryKind, MarginAccount, Position, pricing::realized_pnl};
use crate::{
    FillId,
    futures::types::{ClientOrderId, Leverage, OrderId, Perpetual, PositionSide},
};
use chrono::Utc;
use kraken_core::OrderSide;
use rust_decimal::Decimal;

/// A taker execution about to be booked.
pub(super) struct Execution {
    pub(super) order_id: OrderId,
    pub(super) symbol: Perpetual,
    pub(super) side: OrderSide,
    pub(super) size: Decimal,
    pub(super) price: Decimal,
    pub(super) client_order_id: Option<ClientOrderId>,
    pub(super) kind: FillKind,
    pub(super) leverage: Leverage,
}

impl MarginAccount {
    /// Records the fill, moves the position, and charges the taker fee.
    pub(super) fn book(&mut self, execution: Execution) -> Fill {
        let id = self.mint::<FillId>();
        let fee = self.fee_rate.fee_on(execution.size * execution.price);
        let realized_pnl = self.net_position(&execution);
        let fill = Fill {
            id,
            order_id: execution.order_id,
            symbol: execution.symbol,
            side: execution.side,
            size: execution.size,
            price: execution.price,
            fee,
            realized_pnl,
            kind: execution.kind,
            client_order_id: execution.client_order_id,
            filled_at: Utc::now(),
        };
        self.fills.push(fill.clone());
        self.collateral -= fee;
        fill
    }

    /// The P&L realized when the execution closes part of a position.
    fn net_position(&mut self, execution: &Execution) -> Option<Decimal> {
        let Execution {
            symbol,
            size,
            price,
            leverage,
            ..
        } = execution;
        let (size, price, leverage) = (*size, *price, *leverage);
        let side = PositionSide::from(execution.side);
        let opposite = side.opposite();

        let Some(idx) = self.position_index(symbol, opposite) else {
            self.extend_or_open(symbol, side, size, price, leverage);
            return None;
        };

        let (open_size, entry) = (self.positions[idx].size, self.positions[idx].entry_price);
        if size <= open_size {
            let pnl = realized_pnl(opposite, entry, price, size);
            self.collateral += pnl;
            let remaining = open_size - size;
            if remaining <= Decimal::ZERO {
                self.positions.remove(idx);
            } else {
                self.positions[idx].size = remaining;
                self.positions[idx].updated_at = Utc::now();
            }
            self.record_history(
                HistoryKind::RealizedPnl,
                Some(symbol),
                pnl,
                format!("Closed {size:.8} {opposite} at {price:.2}"),
            );
            Some(pnl)
        } else {
            let pnl = realized_pnl(opposite, entry, price, open_size);
            self.collateral += pnl;
            self.positions.remove(idx);
            self.record_history(
                HistoryKind::RealizedPnl,
                Some(symbol),
                pnl,
                format!("Closed {open_size:.8} {opposite} at {price:.2}, flipping to {side}"),
            );
            self.open_position(symbol, side, size - open_size, price, leverage);
            Some(pnl)
        }
    }

    /// Same-side fills average into the position's entry price.
    fn extend_or_open(
        &mut self,
        symbol: &Perpetual,
        side: PositionSide,
        size: Decimal,
        price: Decimal,
        leverage: Leverage,
    ) {
        let Some(idx) = self.position_index(symbol, side) else {
            self.open_position(symbol, side, size, price, leverage);
            return;
        };
        let existing = &mut self.positions[idx];
        let total_size = existing.size + size;
        existing.entry_price = (existing.size * existing.entry_price + size * price) / total_size;
        existing.size = total_size;
        existing.updated_at = Utc::now();
    }

    fn open_position(
        &mut self,
        symbol: &Perpetual,
        side: PositionSide,
        size: Decimal,
        price: Decimal,
        leverage: Leverage,
    ) {
        let now = Utc::now();
        self.positions.push(Position {
            symbol: symbol.clone(),
            side,
            size,
            entry_price: price,
            leverage,
            unrealized_funding: Decimal::ZERO,
            last_funding_time: now,
            created_at: now,
            updated_at: now,
        });
    }
}
