//! What an order costs, fee included, before it is placed.

use crate::rate::{FeeRate, FeeSchedule};
use kraken_core::{FeePreference, OrderSide};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;
use strum::Display;

/// The order's side of the book: resting makes it the maker, filling at once
/// the taker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Display)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Liquidity {
    Maker,
    Taker,
}

/// Where the estimate's price came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub(crate) enum PriceSource {
    /// The order's limit price.
    Limit,
    /// No limit given: a buy prices at the best ask, as a market order fills.
    BestAsk,
    /// No limit given: a sell prices at the best bid.
    BestBid,
}

/// The best bid and ask when the estimate is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopOfBook {
    pub bid: Decimal,
    pub ask: Decimal,
}

impl TopOfBook {
    /// What an order without a limit fills at: the ask on a buy, the bid on a
    /// sell.
    #[must_use]
    pub const fn touch(&self, side: OrderSide) -> Decimal {
        match side {
            OrderSide::Buy => self.ask,
            OrderSide::Sell => self.bid,
        }
    }
}

/// A pair's legs and the precisions Kraken uses to book a fill. A quote fee
/// rounds at `cost_decimals` and then at `quote_decimals`, a base fee at
/// `lot_decimals`, and the cost at `quote_decimals`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairTerms {
    pub base: String,
    pub quote: String,
    pub cost_decimals: u32,
    pub quote_decimals: u32,
    pub lot_decimals: u32,
}

/// How the order may execute, which bounds its role whatever the book says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Execution {
    /// Rests if it does not cross; fills at once if it does.
    Any,
    /// `post`: rests or is cancelled, so it never pays the taker rate.
    PostOnly,
    /// IOC or FOK: fills at once or is cancelled, so it never rests.
    Immediate,
}

/// The order to price. `fee_in` is `fcib`/`fciq` on the order; Kraken's
/// default is the quote currency on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CostRequest {
    pub side: OrderSide,
    pub volume: Decimal,
    pub limit: Option<Decimal>,
    pub fee_in: FeePreference,
    pub execution: Execution,
}

/// An order's fee and total both ways, as the ledger books one fill: each
/// extra fill rounds on its own. `total_*` is what the order debits (buy) or
/// credits (sell) in the quote currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OrderCost {
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    price: Decimal,
    price_source: PriceSource,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    fee_if_maker: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    fee_if_taker: Decimal,
    fee_currency: String,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    total_if_maker: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    total_if_taker: Decimal,
    total_currency: String,
    likely_role: Liquidity,
}

impl OrderCost {
    /// `None` when the cost, a fee or a total passes `Decimal`'s range (about
    /// 7.9e28): an `Amount` caps its digits, not its size.
    #[must_use]
    pub fn estimate(
        fees: FeeSchedule,
        order: CostRequest,
        terms: &PairTerms,
        book: TopOfBook,
    ) -> Option<Self> {
        let (price, price_source) = match (order.limit, order.side) {
            (Some(limit), _) => (limit, PriceSource::Limit),
            (None, OrderSide::Buy) => (book.touch(order.side), PriceSource::BestAsk),
            (None, OrderSide::Sell) => (book.touch(order.side), PriceSource::BestBid),
        };
        let cost = order.volume.checked_mul(price)?;
        // The ledger books the fill's fee as the trade rounded it, then at the
        // asset's decimals: 0.01574716 → 0.01575 → 0.0158.
        let fee = |rate: FeeRate| {
            Some(match order.fee_in {
                FeePreference::Quote => nearest(
                    nearest(rate.fee_on(cost)?, terms.cost_decimals),
                    terms.quote_decimals,
                ),
                FeePreference::Base => nearest(rate.fee_on(order.volume)?, terms.lot_decimals),
            })
        };
        // Cost and fee book as separate ledger amounts, so the total is their
        // sum after rounding, not the rounded sum.
        let booked_cost = nearest(cost, terms.quote_decimals);
        let total = |fee: Decimal| {
            let quote_fee = match order.fee_in {
                FeePreference::Quote => fee,
                FeePreference::Base => Decimal::ZERO,
            };
            match order.side {
                OrderSide::Buy => booked_cost.checked_add(quote_fee),
                OrderSide::Sell => booked_cost.checked_sub(quote_fee),
            }
        };
        let (fee_if_maker, fee_if_taker) = (fee(fees.maker())?, fee(fees.taker())?);
        Some(Self {
            price,
            price_source,
            fee_if_maker,
            fee_if_taker,
            fee_currency: match order.fee_in {
                FeePreference::Quote => terms.quote.clone(),
                FeePreference::Base => terms.base.clone(),
            },
            total_if_maker: total(fee_if_maker)?,
            total_if_taker: total(fee_if_taker)?,
            total_currency: terms.quote.clone(),
            likely_role: likely_role(order, book),
        })
    }

    #[must_use]
    pub const fn price(&self) -> Decimal {
        self.price
    }

    #[must_use]
    pub fn with_execution(mut self, execution: Execution) -> Self {
        self.likely_role = match execution {
            Execution::PostOnly => Liquidity::Maker,
            Execution::Immediate => Liquidity::Taker,
            Execution::Any => self.likely_role,
        };
        self
    }

    /// `(maker, taker)`.
    #[must_use]
    pub const fn fees(&self) -> (Decimal, Decimal) {
        (self.fee_if_maker, self.fee_if_taker)
    }

    /// `(maker, taker)`.
    #[must_use]
    pub const fn totals(&self) -> (Decimal, Decimal) {
        (self.total_if_maker, self.total_if_taker)
    }

    #[must_use]
    pub fn fee_currency(&self) -> &str {
        &self.fee_currency
    }

    #[must_use]
    pub fn total_currency(&self) -> &str {
        &self.total_currency
    }

    #[must_use]
    pub const fn likely_role(&self) -> Liquidity {
        self.likely_role
    }
}

/// A limit that crosses the book fills at once; one that does not rests. Its
/// execution can rule either out.
fn likely_role(order: CostRequest, book: TopOfBook) -> Liquidity {
    match order.execution {
        Execution::PostOnly => return Liquidity::Maker,
        Execution::Immediate => return Liquidity::Taker,
        Execution::Any => {}
    }
    let crosses = match (order.limit, order.side) {
        (None, _) => true,
        (Some(limit), OrderSide::Buy) => limit >= book.ask,
        (Some(limit), OrderSide::Sell) => limit <= book.bid,
    };
    if crosses {
        Liquidity::Taker
    } else {
        Liquidity::Maker
    }
}

/// Rounded and padded to `decimals`, so `70` publishes as Kraken books it:
/// `70.0000`.
fn nearest(amount: Decimal, decimals: u32) -> Decimal {
    let mut rounded =
        amount.round_dp_with_strategy(decimals, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(decimals);
    rounded
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    /// BTC/USD precisions as Kraken books them.
    fn btc_usd() -> PairTerms {
        PairTerms {
            base: "BTC".into(),
            quote: "USD".into(),
            cost_decimals: 5,
            quote_decimals: 4,
            lot_decimals: 8,
        }
    }

    fn fixture_rates() -> FeeSchedule {
        FeeSchedule::new(
            FeeRate::from_percent(dec!(0.0800)),
            FeeRate::from_percent(dec!(0.2000)),
        )
    }

    fn book() -> TopOfBook {
        TopOfBook {
            bid: dec!(64004.5),
            ask: dec!(64004.6),
        }
    }

    fn order(side: OrderSide, volume: Decimal, limit: Option<Decimal>) -> CostRequest {
        CostRequest {
            side,
            volume,
            limit,
            fee_in: FeePreference::Quote,
            execution: Execution::Any,
        }
    }

    fn estimate(order: CostRequest) -> OrderCost {
        OrderCost::estimate(fixture_rates(), order, &btc_usd(), book())
            .expect("the fixture orders are well inside Decimal's range")
    }

    #[test]
    fn a_cost_past_decimals_range_is_not_estimated() {
        let huge = order(
            OrderSide::Buy,
            dec!(100000000000000000000),
            Some(dec!(10000000000)),
        );
        assert_eq!(
            OrderCost::estimate(fixture_rates(), huge, &btc_usd(), book()),
            None
        );
        // The cost fits Decimal's range; only the cost plus the taker fee
        // passes it.
        let total_past_range = order(
            OrderSide::Buy,
            dec!(7910000000000000000000000000),
            Some(dec!(10)),
        );
        assert_eq!(
            OrderCost::estimate(fixture_rates(), total_past_range, &btc_usd(), book()),
            None
        );
    }

    /// Taker fills and what the ledger booked for each: the fee and the USD
    /// the account paid (buy) or received (sell).
    #[test]
    fn the_fee_and_total_are_what_the_ledger_books() {
        for (side, volume, price, fee, total) in [
            // 0.01574716 rounds twice, to 0.0158.
            (
                OrderSide::Buy,
                dec!(0.00012345),
                dec!(63779.5),
                dec!(0.0158),
                dec!(7.8894),
            ),
            // Rounding the sum would credit 6.4406.
            (
                OrderSide::Sell,
                dec!(0.0001),
                dec!(64535.5),
                dec!(0.0129),
                dec!(6.4407),
            ),
            (
                OrderSide::Buy,
                dec!(0.0001),
                dec!(64539.0),
                dec!(0.0129),
                dec!(6.4668),
            ),
            (
                OrderSide::Sell,
                dec!(0.0002),
                dec!(64475.1),
                dec!(0.0258),
                dec!(12.8692),
            ),
        ] {
            let cost = estimate(order(side, volume, Some(price)));
            assert_eq!(
                (cost.fee_if_taker, cost.total_if_taker),
                (fee, total),
                "{side} {volume} @ {price}"
            );
        }
    }

    /// The ledger booked both post-only fills as maker.
    #[test]
    fn the_maker_fee_and_total_are_what_the_ledger_books() {
        for (side, price, total) in [
            (OrderSide::Buy, dec!(63757.3), dec!(6.3808)),
            (OrderSide::Sell, dec!(63757.4), dec!(6.3706)),
        ] {
            let cost = estimate(order(side, dec!(0.0001), Some(price)));
            assert_eq!(
                (cost.fee_if_maker, cost.total_if_maker),
                (dec!(0.0051), total)
            );
        }
    }

    /// An `fcib` sell: the ledger booked 0.00000025 BTC and
    /// credited the cost alone.
    #[test]
    fn a_fee_in_base_books_at_the_pair_s_lot_decimals() {
        let cost = estimate(CostRequest {
            fee_in: FeePreference::Base,
            ..order(OrderSide::Sell, dec!(0.00012345), Some(dec!(63768.2)))
        });
        assert_eq!(cost.fee_currency, "BTC");
        assert_eq!(cost.fee_if_taker, dec!(0.00000025));
        assert_eq!(cost.total_if_taker, dec!(7.8722));
    }

    #[test]
    fn a_buy_pays_the_fee_on_top_and_a_sell_receives_less() {
        let buy = estimate(order(OrderSide::Buy, dec!(0.001), Some(dec!(50000))));
        assert_eq!(buy.total_if_taker, dec!(50.1));
        let sell = estimate(order(OrderSide::Sell, dec!(0.001), Some(dec!(70000))));
        assert_eq!(sell.total_if_taker, dec!(69.86));
    }

    #[test]
    fn a_maker_rebate_lowers_the_total_below_the_cost() {
        let rebate = FeeSchedule::new(
            FeeRate::from_percent(dec!(-0.0200)),
            FeeRate::from_percent(dec!(0.1000)),
        );
        let buy = order(OrderSide::Buy, dec!(1), Some(dec!(200)));
        let cost = OrderCost::estimate(rebate, buy, &btc_usd(), book())
            .expect("a 200 USD order is well inside Decimal's range");
        assert_eq!(cost.total_if_maker, dec!(199.96));
    }

    /// A whole-number total publishes at `quote_decimals` (`70.0000`), not at
    /// the scale the input arithmetic leaves (`70.000`).
    #[test]
    fn every_figure_publishes_at_the_scale_kraken_books_it() {
        let cost = estimate(CostRequest {
            fee_in: FeePreference::Base,
            ..order(OrderSide::Sell, dec!(0.001), Some(dec!(70000)))
        });
        let json = serde_json::to_value(&cost).unwrap();
        assert_eq!(json["fee_if_taker"], "0.00000200");
        assert_eq!(json["total_if_taker"], "70.0000");
    }

    #[test]
    fn only_a_limit_that_crosses_the_book_is_likely_the_taker() {
        let role = |side, limit| estimate(order(side, dec!(1), Some(limit))).likely_role;
        assert_eq!(role(OrderSide::Buy, dec!(64004.6)), Liquidity::Taker);
        assert_eq!(role(OrderSide::Buy, dec!(64000)), Liquidity::Maker);
        assert_eq!(role(OrderSide::Sell, dec!(64004.5)), Liquidity::Taker);
        assert_eq!(role(OrderSide::Sell, dec!(64010)), Liquidity::Maker);
    }

    #[test]
    fn post_only_is_never_the_taker_and_ioc_never_the_maker() {
        let role = |limit, execution| {
            estimate(CostRequest {
                execution,
                ..order(OrderSide::Buy, dec!(1), Some(limit))
            })
            .likely_role
        };
        assert_eq!(role(dec!(65000), Execution::PostOnly), Liquidity::Maker);
        assert_eq!(role(dec!(60000), Execution::Immediate), Liquidity::Taker);
    }

    #[test]
    fn without_a_limit_a_buy_prices_at_the_ask_as_the_taker() {
        let cost = estimate(order(OrderSide::Buy, dec!(1), None));
        assert_eq!(
            (cost.price, cost.price_source),
            (dec!(64004.6), PriceSource::BestAsk)
        );
        assert_eq!(cost.likely_role, Liquidity::Taker);
    }

    #[test]
    fn without_a_limit_a_sell_prices_at_the_bid_as_the_taker() {
        let cost = estimate(order(OrderSide::Sell, dec!(1), None));
        assert_eq!(
            (cost.price, cost.price_source),
            (dec!(64004.5), PriceSource::BestBid)
        );
        assert_eq!(cost.likely_role, Liquidity::Taker);
    }
}
