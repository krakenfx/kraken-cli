//! Marking a spot account in its starting currency.

use super::{PaperState, Quotes};
use kraken_types::Symbol;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::Serialize;
use std::collections::BTreeSet;

/// Ignores floating-point residue from journals written by older builds.
pub const BALANCE_DUST: Decimal = dec!(0.000000000001);

/// A portfolio marked against one price snapshot. `unmarked` names every
/// held asset the snapshot could not price (sorted, so serialized output is
/// deterministic); completeness is derived, never stored alongside.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Valuation {
    pub value: Decimal,
    pub unmarked: BTreeSet<String>,
}

impl Valuation {
    pub fn is_complete(&self) -> bool {
        self.unmarked.is_empty()
    }
}

impl PaperState {
    /// Mark every balance at the bid of its `asset/starting_currency` quote.
    /// Cash counts 1:1 and a negative balance at face; dust is skipped. An
    /// asset with no usable mark, a non-positive bid included, is reported
    /// unmarked, never valued at zero.
    pub fn valuation(&self, quotes: &Quotes) -> Valuation {
        let mut valuation = Valuation::default();
        let currency = self.starting_currency();
        // Summed in key order, so a 28-digit sum rounds identically every run
        // (the Lab replay's byte-identity).
        for (asset, &amount) in self.balances() {
            if amount.abs() < BALANCE_DUST {
                continue;
            }
            // Checked: a journal is just a file, and a hand-edited or f64-era
            // magnitude must read as unmarked, never panic.
            let contribution = if amount < Decimal::ZERO || asset == currency {
                Some(amount)
            } else {
                Symbol::from_wire(&format!("{asset}/{currency}"))
                    .ok()
                    .and_then(|market| quotes.get(&market))
                    .map(|quote| quote.bid)
                    .filter(|&bid| bid > Decimal::ZERO)
                    .and_then(|bid| amount.checked_mul(bid))
            };
            match contribution.and_then(|held| valuation.value.checked_add(held)) {
                Some(total) => valuation.value = total,
                None => {
                    valuation.unmarked.insert(asset.clone());
                }
            }
        }
        valuation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::{
        AccountEvent,
        fixtures::{mirror, quotes},
    };

    fn holding(balances: &[(&str, Decimal)]) -> PaperState {
        let mut state = PaperState::default();
        state.apply(&AccountEvent::Attached(mirror(balances)));
        state
    }

    /// Cash counts 1:1 and a holding at its bid; what cannot be marked, for
    /// want of a quote or because the product overflows, is named instead.
    #[test]
    fn a_holding_is_marked_at_the_bid_or_named_unmarked() {
        let huge = dec!(60_000_000_000_000_000_000_000_000);
        let cases = [
            (
                vec![("USD", dec!(5_000)), ("BTC", dec!(0.1))],
                dec!(50_000),
                dec!(10_000),
                vec![],
            ),
            (
                vec![("USD", dec!(5_000)), ("BTC", dec!(0.1)), ("ETH", dec!(1))],
                dec!(50_000),
                dec!(10_000),
                vec!["ETH"],
            ),
            (
                vec![("USD", dec!(1_000)), ("BTC", huge)],
                dec!(2_000_000_000_000),
                dec!(1_000),
                vec!["BTC"],
            ),
            // A broken ticker's zero bid is no mark, not a worthless holding.
            (
                vec![("USD", dec!(5_000)), ("BTC", dec!(0.1))],
                Decimal::ZERO,
                dec!(5_000),
                vec!["BTC"],
            ),
        ];
        for (balances, bid, value, unmarked) in cases {
            let valuation = holding(&balances).valuation(&quotes("BTC/USD", bid, bid));
            assert_eq!(valuation.value, value, "{balances:?}");
            let named: Vec<&str> = valuation.unmarked.iter().map(String::as_str).collect();
            assert_eq!(named, unmarked, "{balances:?}");
        }
    }
}
