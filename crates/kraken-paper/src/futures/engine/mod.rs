//! The margin account and its rules: pure, synchronous state transitions.
//! Prices arrive as arguments; nothing here touches the network or the disk.

mod amend;
mod legacy;
mod margin;
mod netting;
mod placement;
mod pricing;
mod reconcile;
mod records;
#[cfg(test)]
mod tests;

use super::{
    Result,
    account::{AccountTerms, TermsUpdate},
    types::{Leverage, Perpetual, PositionSide},
};
use crate::{EventId, IdSequence, Rate};
use chrono::{DateTime, Utc};
pub use records::{Fill, FillKind, HistoryEvent, HistoryKind, Order, OrderStatus, Position};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Every order, fill and history entry an account mints: `FP-00001` on.
const IDS: IdSequence = IdSequence::new("FP-");
/// One collateral currency backing leveraged positions and resting orders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct MarginAccount {
    #[serde(with = "rust_decimal::serde::str")]
    pub(crate) collateral: Decimal,
    pub(crate) currency: String,
    pub(crate) fee_rate: Rate,
    #[serde(with = "rust_decimal::serde::str")]
    pub(crate) starting_collateral: Decimal,
    pub(crate) open_orders: Vec<Order>,
    pub(crate) positions: Vec<Position>,
    pub(crate) fills: Vec<Fill>,
    pub(crate) history: Vec<HistoryEvent>,
    pub(crate) leverage_preferences: BTreeMap<Perpetual, Leverage>,
    next_id: u64,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) updated_at: DateTime<Utc>,
    pub(crate) last_reconciled_at: Option<DateTime<Utc>>,
}

impl MarginAccount {
    pub(crate) fn new(terms: &AccountTerms) -> Self {
        let now = Utc::now();
        Self {
            collateral: terms.collateral(),
            currency: terms.currency().to_owned(),
            fee_rate: terms.fee_rate(),
            starting_collateral: terms.collateral(),
            open_orders: Vec::new(),
            positions: Vec::new(),
            fills: Vec::new(),
            history: Vec::new(),
            leverage_preferences: BTreeMap::new(),
            next_id: 1,
            created_at: now,
            updated_at: now,
            last_reconciled_at: None,
        }
    }

    /// The terms a reset starts over at: `update` over the stored ones.
    pub(crate) fn reset_terms(&self, update: TermsUpdate) -> Result<AccountTerms> {
        update.apply_to_parts(
            self.starting_collateral,
            self.currency.clone(),
            self.fee_rate,
        )
    }

    /// The position on `symbol` exposed to `side`, if one is open.
    fn position(&self, symbol: &Perpetual, side: PositionSide) -> Option<&Position> {
        self.position_index(symbol, side)
            .map(|i| &self.positions[i])
    }

    fn position_index(&self, symbol: &Perpetual, side: PositionSide) -> Option<usize> {
        self.positions
            .iter()
            .position(|p| &p.symbol == symbol && p.side == side)
    }

    pub(crate) fn set_leverage(&mut self, symbol: Perpetual, leverage: Leverage) {
        self.leverage_preferences.insert(symbol, leverage);
        self.updated_at = Utc::now();
    }

    /// Ids for orders, fills and history share one sequence.
    fn mint<T: From<String>>(&mut self) -> T {
        let id = IDS.id(self.next_id);
        self.next_id += 1;
        T::from(id)
    }

    fn record_history(
        &mut self,
        kind: HistoryKind,
        symbol: Option<&Perpetual>,
        amount: Decimal,
        details: String,
    ) {
        let id = self.mint::<EventId>();
        self.history.push(HistoryEvent {
            id,
            kind,
            symbol: symbol.cloned(),
            amount,
            details,
            timestamp: Utc::now(),
        });
    }
}
