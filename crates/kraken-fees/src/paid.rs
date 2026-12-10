//! Actual fees debited by the ledger, grouped without mixing currencies.

use crate::Liquidity;
use rust_decimal::Decimal;
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Display};

/// Executed base volume. Only fees can be signed rebates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillVolume(Decimal);

impl TryFrom<Decimal> for FillVolume {
    type Error = ReceiptError;

    fn try_from(value: Decimal) -> Result<Self, Self::Error> {
        if value > Decimal::ZERO {
            Ok(Self(value))
        } else {
            Err(ReceiptError::InvalidVolume(value))
        }
    }
}

/// The fee on one ledger entry. A negative debit is a rebate.
pub struct FeeDebit<Currency> {
    pub currency: Currency,
    pub amount: Decimal,
}

/// One execution with its ledger entries already joined.
pub struct FillFees<OrderId, Currency> {
    pub order: OrderId,
    pub pair: String,
    pub role: Liquidity,
    pub volume: FillVolume,
    pub debits: Vec<FeeDebit<Currency>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReceiptError {
    #[error("executed fill volume must be positive, got {0}")]
    InvalidVolume(Decimal),
    #[error("fee receipt total exceeds decimal range")]
    Overflow,
    #[error("order {0} has fills in different pairs")]
    InconsistentPair(String),
}

/// An exact amount in the currency that keys the total.
#[derive(Debug, Default, Serialize)]
#[serde(transparent)]
pub struct FeeTotal(#[serde(with = "rust_decimal::serde::str")] Decimal);

impl FeeTotal {
    #[must_use]
    pub const fn amount(&self) -> Decimal {
        self.0
    }
}

/// Base volumes by role and actual fee debits by currency for one order.
#[derive(Debug, Serialize)]
pub struct OrderFees<Currency> {
    pub pair: String,
    #[serde(with = "rust_decimal::serde::str")]
    pub maker_volume: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub taker_volume: Decimal,
    pub fees: BTreeMap<Currency, FeeTotal>,
}

/// Only currencies with a recorded nonzero fee contribute to the totals.
#[derive(Debug, Serialize)]
pub struct PaidFees<OrderId, Currency> {
    pub orders: BTreeMap<OrderId, OrderFees<Currency>>,
    pub totals: BTreeMap<Currency, FeeTotal>,
    /// Requested orders for which the account reported no executions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub orders_without_fills: Vec<OrderId>,
}

impl<OrderId, Currency> Default for PaidFees<OrderId, Currency> {
    fn default() -> Self {
        Self {
            orders: BTreeMap::new(),
            totals: BTreeMap::new(),
            orders_without_fills: Vec::new(),
        }
    }
}

impl<OrderId: Ord + Display, Currency: Ord + Clone> PaidFees<OrderId, Currency> {
    /// Reconcile the base-volume and fee totals of individual executions.
    pub fn from_fills(
        fills: impl IntoIterator<Item = FillFees<OrderId, Currency>>,
        requested: impl IntoIterator<Item = OrderId>,
    ) -> Result<Self, ReceiptError> {
        let mut report = Self::default();
        for fill in fills {
            use std::collections::btree_map::Entry;
            let order = match report.orders.entry(fill.order) {
                Entry::Occupied(entry) => {
                    if entry.get().pair != fill.pair {
                        return Err(ReceiptError::InconsistentPair(entry.key().to_string()));
                    }
                    entry.into_mut()
                }
                Entry::Vacant(entry) => entry.insert(OrderFees {
                    pair: fill.pair,
                    maker_volume: Decimal::ZERO,
                    taker_volume: Decimal::ZERO,
                    fees: BTreeMap::new(),
                }),
            };
            let volume = match fill.role {
                Liquidity::Maker => &mut order.maker_volume,
                Liquidity::Taker => &mut order.taker_volume,
            };
            add(volume, fill.volume.0)?;
            for debit in fill.debits.into_iter().filter(|fee| !fee.amount.is_zero()) {
                add(
                    &mut order.fees.entry(debit.currency.clone()).or_default().0,
                    debit.amount,
                )?;
                add(
                    &mut report.totals.entry(debit.currency).or_default().0,
                    debit.amount,
                )?;
            }
        }
        report.orders_without_fills = requested
            .into_iter()
            .filter(|order| !report.orders.contains_key(order))
            .collect();
        report.orders_without_fills.sort_unstable();
        Ok(report)
    }
}

fn add(total: &mut Decimal, value: Decimal) -> Result<(), ReceiptError> {
    *total = total.checked_add(value).ok_or(ReceiptError::Overflow)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fill_has_positive_base_volume_even_when_its_fee_is_a_rebate() {
        assert!(FillVolume::try_from(Decimal::ZERO).is_err());
        assert!(FillVolume::try_from(-Decimal::ONE).is_err());
        let fill = FillFees {
            order: "order",
            pair: "BTC/USD".into(),
            role: Liquidity::Maker,
            volume: FillVolume::try_from(Decimal::ONE).unwrap(),
            debits: vec![FeeDebit {
                currency: "USD",
                amount: -Decimal::ONE,
            }],
        };
        let report = PaidFees::from_fills([fill], []).unwrap();
        assert_eq!(report.totals["USD"].amount(), -Decimal::ONE);
        assert_eq!(report.orders["order"].maker_volume, Decimal::ONE);
    }
}
