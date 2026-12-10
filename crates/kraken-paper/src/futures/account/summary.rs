//! Read models of an account, valued at what one reconcile priced.

use crate::{
    Pnl,
    futures::{
        DEFAULT_MAINTENANCE_MARGIN_RATE,
        engine::{MarginAccount, Position},
        market::Marks,
        types::Perpetual,
    },
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

/// How current a read is: when the account was last fully priced, and what
/// this read could not price.
#[derive(Debug, Clone, PartialEq)]
pub struct Freshness {
    /// Unchanged by a reconcile that left a symbol unpriced.
    pub last_reconciled_at: Option<DateTime<Utc>>,
    pub unpriced_symbols: Vec<Perpetual>,
}

impl Freshness {
    fn of(account: &MarginAccount, marks: &Marks) -> Self {
        Self {
            last_reconciled_at: account.last_reconciled_at,
            unpriced_symbols: marks.unpriced.iter().cloned().collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Balance {
    pub collateral: Decimal,
    pub currency: String,
    pub unrealized_pnl: Decimal,
    pub used_margin: Decimal,
    pub available_margin: Decimal,
    pub open_orders: usize,
    pub positions: usize,
    pub freshness: Freshness,
}

impl Balance {
    pub(crate) fn priced(account: &MarginAccount, marks: &Marks) -> Self {
        Self {
            collateral: account.collateral,
            currency: account.currency.clone(),
            unrealized_pnl: account.unrealized_pnl(&marks.mark),
            used_margin: account.used_margin(),
            available_margin: account.available_margin(&marks.mark),
            open_orders: account.open_orders.len(),
            positions: account.positions.len(),
            freshness: Freshness::of(account, marks),
        }
    }
}

/// Performance since the account opened, over the account as `balance`
/// reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub balance: Balance,
    pub starting_collateral: Decimal,
    pub equity: Decimal,
    pub pnl: Pnl,
    pub total_fills: usize,
}

impl Status {
    pub(crate) fn priced(account: &MarginAccount, marks: &Marks) -> Self {
        let balance = Balance::priced(account, marks);
        let equity = balance.collateral + balance.unrealized_pnl;
        Self {
            starting_collateral: account.starting_collateral,
            equity,
            pnl: Pnl::between(account.starting_collateral, equity),
            total_fills: account.fills.len(),
            balance,
        }
    }
}

/// One position, valued. `None` where the venue gave its symbol no ticker.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionView {
    pub position: Position,
    pub mark_price: Option<Decimal>,
    pub liquidation_price: Decimal,
}

impl PositionView {
    pub fn unrealized_pnl(&self) -> Option<Decimal> {
        self.mark_price
            .map(|mark| self.position.unrealized_pnl(mark))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Positions {
    pub positions: Vec<PositionView>,
    pub freshness: Freshness,
}

impl Positions {
    /// A position without a mark is valued at its entry price.
    pub(crate) fn priced(account: &MarginAccount, marks: &Marks) -> Self {
        let positions = account
            .positions
            .iter()
            .map(|p| PositionView {
                position: p.clone(),
                mark_price: (!marks.unpriced.contains(&p.symbol))
                    .then(|| marks.mark.get(&p.symbol).copied().unwrap_or(p.entry_price)),
                liquidation_price: p.liquidation_price(DEFAULT_MAINTENANCE_MARGIN_RATE),
            })
            .collect();
        Self {
            positions,
            freshness: Freshness::of(account, marks),
        }
    }
}
