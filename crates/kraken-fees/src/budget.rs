//! Size a spot buy in base lots for a fee-inclusive quote-currency budget.

use crate::{CostRequest, Execution, FeeSchedule, OrderCost, PairTerms, TopOfBook};
use kraken_core::{FeePreference, OrderSide};
use num_bigint::BigUint;
use num_integer::Integer;
use rust_decimal::Decimal;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BudgetError {
    #[error("the budget or price is outside the supported range")]
    OutOfRange,
    #[error("the budget buys less than the minimum volume of {0}")]
    BelowVolume(Decimal),
    #[error("the budget buys less than the minimum order cost of {0}")]
    BelowCost(Decimal),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpendQuote {
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    pub volume: Decimal,
    pub cost: OrderCost,
}

impl SpendQuote {
    /// Reserve for per-fill ledger rounding at the more expensive fee rate.
    /// If a lot costs less than a quote unit, that reserve can leave a
    /// substantial part of the budget unused.
    /// Market buys use the current ask; the price can move before a fill.
    pub fn buy(
        budget: Decimal,
        fees: FeeSchedule,
        limit: Option<Decimal>,
        terms: &PairTerms,
        book: TopOfBook,
        minimum: &kraken_core::PairLimits,
    ) -> Result<Self, BudgetError> {
        let price = limit.unwrap_or(book.ask);
        if budget <= Decimal::ZERO
            || price <= Decimal::ZERO
            || terms
                .lot_decimals
                .max(terms.cost_decimals)
                .max(terms.quote_decimals)
                > Decimal::MAX_SCALE
        {
            return Err(BudgetError::OutOfRange);
        }
        let rate = fees
            .taker()
            .percent()
            .max(fees.maker().percent())
            .max(Decimal::ZERO);
        let volume = budget_volume(budget, price, rate, terms)?;
        let cost = OrderCost::estimate(
            fees,
            CostRequest {
                side: OrderSide::Buy,
                volume,
                limit,
                fee_in: FeePreference::Quote,
                execution: Execution::Any,
            },
            terms,
            book,
        )
        .ok_or(BudgetError::OutOfRange)?;
        let lot = Decimal::new(1, terms.lot_decimals);
        if volume < minimum.ordermin.max(lot) {
            return Err(BudgetError::BelowVolume(minimum.ordermin.max(lot)));
        }
        let notional = volume.checked_mul(price).ok_or(BudgetError::OutOfRange)?;
        if let Some(minimum) = minimum.costmin.filter(|minimum| notional < *minimum) {
            return Err(BudgetError::BelowCost(minimum));
        }
        Ok(Self { volume, cost })
    }
}

/// Use a common integer scale so a sub-cent fee on one lot cannot round away
/// before we bound a whole order. The inputs bound the scale to 86 places.
fn budget_volume(
    budget: Decimal,
    price: Decimal,
    rate: Decimal,
    terms: &PairTerms,
) -> Result<Decimal, BudgetError> {
    let lot_scale = terms.lot_decimals;
    let price_scale = price.scale() + lot_scale;
    let fee_scale = price_scale + rate.scale() + 2;
    let scale = fee_scale
        .max(budget.scale())
        .max(terms.cost_decimals.max(terms.quote_decimals) + 1);
    let unit = |places| BigUint::from(10u8).pow(scale - places);
    let coefficient = |d: Decimal| BigUint::from(d.mantissa().unsigned_abs());
    let price_ticks = coefficient(price) * unit(price_scale);
    let fee_ticks = coefficient(price) * coefficient(rate) * unit(fee_scale);
    let quote_unit = unit(terms.quote_decimals);
    let trade_unit = unit(terms.cost_decimals);
    // The trade fee rounds first. If the ledger is coarser, half a trade
    // unit below its midpoint already books the next ledger unit.
    let fee_unit = std::cmp::max(&trade_unit, &quote_unit);
    let fee_midpoint = if trade_unit < quote_unit {
        (&quote_unit - &trade_unit) / 2u8
    } else {
        &trade_unit / 2u8
    };
    let debit = per_lot_bound(price_ticks, &quote_unit, &(&quote_unit / 2u8))
        + per_lot_bound(fee_ticks, fee_unit, &fee_midpoint);
    let mut lots = coefficient(budget) * unit(budget.scale()) / debit;
    let mut lot_scale = lot_scale;
    let largest = coefficient(Decimal::MAX);
    while lots > largest && lot_scale > 0 {
        lots /= 10u8;
        lot_scale -= 1;
    }
    let lots = i128::try_from(lots).map_err(|_| BudgetError::OutOfRange)?;
    Decimal::try_from_i128_with_scale(lots, lot_scale).map_err(|_| BudgetError::OutOfRange)
}

/// Whole units per lot book exactly. For its remainder, the first extra
/// unit needs `m = ceil(midpoint / remainder)` lots. Each subsequent unit
/// costs at least as many lots since the midpoint is at most half a unit.
/// Bounding every fill by the same amount per lot covers any partition.
fn per_lot_bound(raw: BigUint, unit: &BigUint, midpoint: &BigUint) -> BigUint {
    let remainder = &raw % unit;
    if remainder == BigUint::ZERO {
        return raw;
    }
    let lots = midpoint.div_ceil(&remainder);
    raw - remainder + unit.div_ceil(&lots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FeeRate;
    use kraken_core::PairLimits;
    use rust_decimal_macros::dec;

    fn usd_terms(base: &str) -> PairTerms {
        PairTerms {
            base: base.into(),
            quote: "USD".into(),
            cost_decimals: 5,
            quote_decimals: 4,
            lot_decimals: 8,
        }
    }

    fn quote(budget: Decimal, min: Decimal) -> Result<SpendQuote, BudgetError> {
        let fees = FeeSchedule::new(
            FeeRate::from_percent(dec!(0.08)),
            FeeRate::from_percent(dec!(0.2)),
        );
        let terms = usd_terms("BTC");
        let book = TopOfBook {
            bid: dec!(49999),
            ask: dec!(50000),
        };
        let limits = PairLimits {
            ordermin: min,
            costmin: Some(dec!(0.50)),
            lot_decimals: 8,
        };
        SpendQuote::buy(budget, fees, None, &terms, book, &limits)
    }

    #[test]
    fn a_fifty_dollar_budget_buys_whole_lots_including_the_fee() {
        let quote = quote(dec!(50), dec!(0.00001)).unwrap();
        assert_eq!(quote.volume, dec!(0.00099557));
        assert!(quote.cost.totals().1 <= dec!(50));
    }

    #[test]
    fn two_fills_can_overdraw_a_limit_buy_sized_for_one_fill() {
        let fees = FeeSchedule::from_quoted(FeeRate::from_percent(dec!(0.40)), None);
        for (base, price, single_fill_volume, first_fill) in [
            ("ETH", dec!(3000), dec!(0.03320053), dec!(0.01000375)),
            ("DOGE", dec!(0.10), dec!(996.01593625), dec!(100.1125)),
        ] {
            let terms = usd_terms(base);
            let book = TopOfBook {
                bid: price,
                ask: price,
            };
            let debit = |volume| {
                let order = CostRequest {
                    side: OrderSide::Buy,
                    volume,
                    limit: Some(price),
                    fee_in: FeePreference::Quote,
                    execution: Execution::Any,
                };
                OrderCost::estimate(fees, order, &terms, book)
                    .unwrap()
                    .totals()
                    .1
            };
            let split_debit = |volume| debit(first_fill) + debit(volume - first_fill);
            assert_eq!(debit(single_fill_volume), dec!(100));
            assert_eq!(split_debit(single_fill_volume), dec!(100.0001));
            let minimum = PairLimits {
                ordermin: dec!(0.00001),
                costmin: None,
                lot_decimals: 8,
            };
            let quote =
                SpendQuote::buy(dec!(100), fees, Some(price), &terms, book, &minimum).unwrap();
            assert!(quote.volume > first_fill && split_debit(quote.volume) <= dec!(100));
        }
    }

    #[test]
    fn refuses_both_pair_minimums_before_submission() {
        assert_eq!(
            quote(dec!(1), dec!(0.0001)),
            Err(BudgetError::BelowVolume(dec!(0.0001)))
        );
        assert_eq!(
            quote(dec!(0.4), dec!(0.000001)),
            Err(BudgetError::BelowCost(dec!(0.50)))
        );
    }

    #[test]
    fn separate_booking_rounds_never_overdraw_the_budget() {
        for units in 100000..100130 {
            let budget = Decimal::new(units, 5);
            let quote = quote(budget, dec!(0.000001)).unwrap();
            assert!(quote.cost.totals().1 <= budget);
        }
    }

    proptest::proptest! {
        #[test]
        fn any_size_fill_fits_the_per_lot_bound(raw in 1u32..10000, lots in 1u32..1000, double_round in proptest::bool::ANY) {
            let amount = raw * lots;
            let trade = if double_round { (amount + 50) / 100 * 100 } else { amount };
            let booked = (trade + 500) / 1000 * 1000;
            let midpoint = if double_round { 450u32 } else { 500 };
            let bound = per_lot_bound(raw.into(), &1000u32.into(), &midpoint.into());
            proptest::prop_assert!(BigUint::from(booked) <= bound * lots);
        }
    }
}
