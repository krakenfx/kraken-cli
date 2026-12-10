//! The fee report an agent reads: each pair's rates and next tier.

use crate::{
    cost::OrderCost,
    rate::FeeSchedule,
    tier::{Condition, Metric, Tier, TierInputs, TierSchedule},
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use std::{collections::HashMap, hash::Hash};

/// What an agent reads where the public API reports nothing:
/// `"not_reported"`, never a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotReported {
    NotReported,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeesError {
    /// Kraken's reply has no rate for a pair that was asked for.
    #[error("Kraken returned no fee rate for {0}")]
    UnknownPair(String),
}

/// An amount in one currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Volume {
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    amount: Decimal,
    currency: String,
}

impl Volume {
    #[must_use]
    pub fn new(amount: Decimal, currency: impl Into<String>) -> Self {
        Self {
            amount,
            currency: currency.into(),
        }
    }

    #[must_use]
    pub const fn amount(&self) -> Decimal {
        self.amount
    }

    #[must_use]
    pub fn currency(&self) -> &str {
        &self.currency
    }
}

/// What Kraken quotes for one pair: its rates, and its schedule when asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairRates {
    fees: FeeSchedule,
    schedule: Option<TierSchedule>,
}

impl PairRates {
    #[must_use]
    pub const fn new(fees: FeeSchedule, schedule: Option<TierSchedule>) -> Self {
        Self { fees, schedule }
    }
}

/// How far one metric is from a next-tier threshold. `remaining` is zero
/// once the threshold is met.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Distance {
    metric: Metric,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    threshold: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    current: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    remaining: Decimal,
}

impl Distance {
    fn new(condition: Condition, inputs: &TierInputs) -> Self {
        let current = inputs.value(condition.metric());
        Self {
            metric: condition.metric(),
            threshold: condition.threshold(),
            current,
            remaining: (condition.threshold() - current).max(Decimal::ZERO),
        }
    }

    #[must_use]
    pub const fn metric(&self) -> Metric {
        self.metric
    }

    #[must_use]
    pub const fn remaining(&self) -> Decimal {
        self.remaining
    }
}

/// The thresholds that reach the next tier, any one of which is enough.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ReachedBy {
    Listed(Vec<Distance>),
    /// The tier lists no threshold the public API documents.
    NotReported(NotReported),
}

/// The tier after the account's current one. Publishes as `null` at the top
/// tier and as `"not_reported"` when the schedule cannot name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum NextTier {
    Top,
    Next {
        #[serde(flatten)]
        fees: FeeSchedule,
        reached_by: ReachedBy,
    },
    NotReported(NotReported),
}

impl NextTier {
    fn of(schedule: Option<&TierSchedule>, inputs: &TierInputs) -> Self {
        let unknown = Self::NotReported(NotReported::NotReported);
        let Some(tiers) = schedule.map(TierSchedule::tiers) else {
            return unknown;
        };
        let Some(active) = tiers.iter().position(Tier::is_active) else {
            return unknown;
        };
        let Some(next) = tiers.get(active + 1) else {
            return Self::Top;
        };
        let reached_by = if next.conditions().is_empty() {
            ReachedBy::NotReported(NotReported::NotReported)
        } else {
            ReachedBy::Listed(
                next.conditions()
                    .iter()
                    .map(|condition| Distance::new(*condition, inputs))
                    .collect(),
            )
        };
        Self::Next {
            fees: next.fees(),
            reached_by,
        }
    }
}

/// One pair's fees, under the pair as the user typed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PairFees {
    pair: String,
    #[serde(flatten)]
    fees: FeeSchedule,
    next_tier: NextTier,
    /// The public API has no fee-promotion data.
    promotion: NotReported,
}

impl PairFees {
    #[must_use]
    pub fn pair(&self) -> &str {
        &self.pair
    }

    #[must_use]
    pub const fn fees(&self) -> FeeSchedule {
        self.fees
    }

    #[must_use]
    pub const fn next_tier(&self) -> &NextTier {
        &self.next_tier
    }
}

/// The account's fee picture at `as_of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("dependentRequired" = {"volume": ["cost"]})))]
pub struct FeeReport {
    as_of: DateTime<Utc>,
    volume_30d: Volume,
    tier_inputs: TierInputs,
    pairs: Vec<PairFees>,
    /// Only when an order was priced.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "OrderCost"))]
    cost: Option<OrderCost>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        with = "rust_decimal::serde::str_option"
    )]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    volume: Option<Decimal>,
}

impl FeeReport {
    /// Joins each requested pair to its rates by `K`, the caller's pair
    /// identity, so `BTC/USD` and `XBTUSD` both find Kraken's `XXBTZUSD` row.
    ///
    /// # Errors
    /// [`FeesError::UnknownPair`] names the first pair `rates` has no entry
    /// for.
    pub fn assemble<K: Eq + Hash>(
        as_of: DateTime<Utc>,
        volume_30d: Volume,
        tier_inputs: TierInputs,
        requested: impl IntoIterator<Item = (String, K)>,
        rates: &HashMap<K, PairRates>,
    ) -> Result<Self, FeesError> {
        let pairs = requested
            .into_iter()
            .map(|(pair, key)| {
                let quoted = rates
                    .get(&key)
                    .ok_or_else(|| FeesError::UnknownPair(pair.clone()))?;
                Ok(PairFees {
                    pair,
                    fees: quoted.fees,
                    next_tier: NextTier::of(quoted.schedule.as_ref(), &tier_inputs),
                    promotion: NotReported::NotReported,
                })
            })
            .collect::<Result<_, FeesError>>()?;
        Ok(Self {
            as_of,
            volume_30d,
            tier_inputs,
            pairs,
            cost: None,
            volume: None,
        })
    }

    #[must_use]
    pub fn with_spend(self, quote: crate::SpendQuote) -> Self {
        Self {
            volume: Some(quote.volume),
            ..self.with_cost(quote.cost)
        }
    }

    #[must_use]
    pub const fn volume(&self) -> Option<Decimal> {
        self.volume
    }

    #[must_use]
    pub fn with_cost(self, cost: OrderCost) -> Self {
        Self {
            cost: Some(cost),
            ..self
        }
    }

    #[must_use]
    pub const fn cost(&self) -> Option<&OrderCost> {
        self.cost.as_ref()
    }

    #[must_use]
    pub const fn as_of(&self) -> DateTime<Utc> {
        self.as_of
    }

    #[must_use]
    pub const fn volume_30d(&self) -> &Volume {
        &self.volume_30d
    }

    #[must_use]
    pub const fn tier_inputs(&self) -> &TierInputs {
        &self.tier_inputs
    }

    #[must_use]
    pub fn pairs(&self) -> &[PairFees] {
        &self.pairs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rate::FeeRate, tier::Tier};
    use proptest::prelude::*;
    use rust_decimal_macros::dec;

    fn rates(maker: Decimal, taker: Decimal) -> FeeSchedule {
        FeeSchedule::new(FeeRate::from_percent(maker), FeeRate::from_percent(taker))
    }

    /// The fixture account qualifies for the 500k tier through assets on
    /// the platform, with almost no Spot volume.
    fn fixture_inputs() -> TierInputs {
        TierInputs::new(dec!(875), dec!(569), dec!(696629))
    }

    fn report(schedule: Option<TierSchedule>) -> FeeReport {
        let quoted = PairRates::new(rates(dec!(0.0800), dec!(0.2000)), schedule);
        FeeReport::assemble(
            DateTime::UNIX_EPOCH,
            Volume::new(dec!(875), "USD"),
            fixture_inputs(),
            [("BTC/USD".to_owned(), "XXBTZUSD")],
            &HashMap::from([("XXBTZUSD", quoted)]),
        )
        .unwrap()
    }

    #[test]
    fn the_next_tier_shows_every_condition_with_its_distance() {
        let schedule = TierSchedule::new(vec![
            Tier::new(rates(dec!(0.0800), dec!(0.2000)), Vec::new(), true),
            Tier::new(
                rates(dec!(0.0600), dec!(0.1800)),
                vec![
                    Condition::new(Metric::SpotVolume30d, dec!(1000000)),
                    Condition::new(Metric::AssetsOnPlatform, dec!(1000000)),
                ],
                false,
            ),
        ]);
        let published = serde_json::to_value(report(Some(schedule))).unwrap();
        let next = &published["pairs"][0]["next_tier"];
        assert_eq!(next["taker_pct"], "0.1800");
        assert_eq!(next["reached_by"][0]["remaining"], "999125");
        assert_eq!(next["reached_by"][1]["metric"], "assets_on_platform");
        assert_eq!(next["reached_by"][1]["remaining"], "303371");
    }

    #[test]
    fn a_next_tier_without_documented_thresholds_reports_none() {
        let schedule = TierSchedule::new(vec![
            Tier::new(rates(dec!(0.0800), dec!(0.2000)), Vec::new(), true),
            Tier::new(rates(dec!(0.0000), dec!(0.1000)), Vec::new(), false),
        ]);
        let published = serde_json::to_value(report(Some(schedule))).unwrap();
        assert_eq!(
            published["pairs"][0]["next_tier"]["reached_by"],
            "not_reported"
        );
    }

    #[test]
    fn the_top_tier_publishes_a_null_next_tier() {
        let schedule = TierSchedule::new(vec![Tier::new(
            rates(dec!(0.0000), dec!(0.0500)),
            Vec::new(),
            true,
        )]);
        let published = serde_json::to_value(report(Some(schedule))).unwrap();
        assert!(published["pairs"][0]["next_tier"].is_null());
    }

    #[test]
    fn a_schedule_with_no_active_tier_names_no_next_tier() {
        let schedule = TierSchedule::new(vec![
            Tier::new(rates(dec!(0.4000), dec!(0.8000)), Vec::new(), false),
            Tier::new(rates(dec!(0.3000), dec!(0.6000)), Vec::new(), false),
        ]);
        let published = serde_json::to_value(report(Some(schedule))).unwrap();
        assert_eq!(published["pairs"][0]["next_tier"], "not_reported");
    }

    #[test]
    fn a_pair_without_a_schedule_reports_no_next_tier() {
        let published = serde_json::to_value(report(None)).unwrap();
        assert_eq!(published["pairs"][0]["next_tier"], "not_reported");
        assert_eq!(published["pairs"][0]["promotion"], "not_reported");
    }

    #[test]
    fn a_requested_pair_without_rates_names_the_pair_as_typed() {
        let error = FeeReport::assemble(
            DateTime::UNIX_EPOCH,
            Volume::new(dec!(0), "USD"),
            fixture_inputs(),
            [("DOGE/EUR".to_owned(), "XDGEUR")],
            &HashMap::<&str, PairRates>::new(),
        )
        .unwrap_err();
        assert_eq!(error, FeesError::UnknownPair("DOGE/EUR".into()));
    }

    proptest! {
        #[test]
        fn remaining_is_never_negative_and_is_zero_only_once_met(
            threshold in 0u64..10_000_000,
            current in 0u64..10_000_000,
        ) {
            let (threshold, current) = (Decimal::from(threshold), Decimal::from(current));
            let inputs = TierInputs::new(current, Decimal::ZERO, Decimal::ZERO);
            let distance =
                Distance::new(Condition::new(Metric::SpotVolume30d, threshold), &inputs);
            prop_assert!(distance.remaining() >= Decimal::ZERO);
            prop_assert_eq!(distance.remaining().is_zero(), current >= threshold);
        }
    }
}
