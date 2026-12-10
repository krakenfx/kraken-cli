//! A pair's fee schedule: its tiers and the thresholds that reach them.

use crate::rate::FeeSchedule;
use rust_decimal::Decimal;
use serde::Serialize;

/// A value Kraken checks against each tier's thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Metric {
    // Explicit: `snake_case` would publish `spot_volume30d`.
    #[serde(rename = "spot_volume_30d")]
    SpotVolume30d,
    #[serde(rename = "futures_volume_30d")]
    FuturesVolume30d,
    #[serde(rename = "assets_on_platform")]
    AssetsOnPlatform,
}

impl Metric {
    pub const ALL: [Self; 3] = [
        Self::SpotVolume30d,
        Self::FuturesVolume30d,
        Self::AssetsOnPlatform,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SpotVolume30d => "30-day spot volume",
            Self::FuturesVolume30d => "30-day futures volume",
            Self::AssetsOnPlatform => "assets on platform",
        }
    }
}

/// A threshold that reaches a tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Condition {
    metric: Metric,
    threshold: Decimal,
}

impl Condition {
    #[must_use]
    pub const fn new(metric: Metric, threshold: Decimal) -> Self {
        Self { metric, threshold }
    }

    pub(crate) const fn metric(&self) -> Metric {
        self.metric
    }

    pub(crate) const fn threshold(&self) -> Decimal {
        self.threshold
    }
}

/// The account's value of each metric, summed over the account and its
/// subaccounts, in the volume currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TierInputs {
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    spot_volume_30d: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    futures_volume_30d: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    #[cfg_attr(feature = "schema", schemars(with = "Decimal"))]
    assets_on_platform: Decimal,
}

impl TierInputs {
    #[must_use]
    pub const fn new(
        spot_volume_30d: Decimal,
        futures_volume_30d: Decimal,
        assets_on_platform: Decimal,
    ) -> Self {
        Self {
            spot_volume_30d,
            futures_volume_30d,
            assets_on_platform,
        }
    }

    #[must_use]
    pub const fn value(&self, metric: Metric) -> Decimal {
        match metric {
            Metric::SpotVolume30d => self.spot_volume_30d,
            Metric::FuturesVolume30d => self.futures_volume_30d,
            Metric::AssetsOnPlatform => self.assets_on_platform,
        }
    }
}

/// One tier: its rates and its thresholds, any one of which is enough. A tier
/// with no condition is the base tier, or one reached only by conditions the
/// public API does not document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier {
    fees: FeeSchedule,
    conditions: Vec<Condition>,
    active: bool,
}

impl Tier {
    #[must_use]
    pub fn new(fees: FeeSchedule, conditions: Vec<Condition>, active: bool) -> Self {
        Self {
            fees,
            conditions,
            active,
        }
    }

    pub(crate) const fn fees(&self) -> FeeSchedule {
        self.fees
    }

    pub(crate) fn conditions(&self) -> &[Condition] {
        &self.conditions
    }

    pub(crate) const fn is_active(&self) -> bool {
        self.active
    }
}

/// Every tier of one pair, lowest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierSchedule(Vec<Tier>);

impl TierSchedule {
    #[must_use]
    pub fn new(tiers: Vec<Tier>) -> Self {
        Self(tiers)
    }

    pub(crate) fn tiers(&self) -> &[Tier] {
        &self.0
    }
}
