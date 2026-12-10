use crate::{
    Asset, CommaList, Delivery, KeyedRows, Pair,
    spot::{AssetClass, Endpoint, Private, RebaseMultiplier, sealed::Sealed},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

/// TradeVolume accepts a comma-separated Spot list or a homogeneous array of
/// assets with an explicit derivatives class.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum FeePairs {
    Spot(CommaList<Pair>),
    Derivatives(Vec<DerivativeFeePair>),
}

#[derive(Debug, Clone, Serialize)]
pub struct DerivativeFeePair {
    asset: kraken_types::futures::Perpetual,
    aclass: AssetClass,
}

impl From<kraken_types::futures::Perpetual> for DerivativeFeePair {
    fn from(asset: kraken_types::futures::Perpetual) -> Self {
        Self {
            asset,
            aclass: AssetClass::Derivatives,
        }
    }
}

impl FeePairs {
    fn is_empty(&self) -> bool {
        match self {
            Self::Spot(pairs) => pairs.is_empty(),
            Self::Derivatives(pairs) => pairs.is_empty(),
        }
    }
}

impl Default for FeePairs {
    fn default() -> Self {
        Self::Spot(CommaList::default())
    }
}

/// `POST /0/private/TradeVolume`.
#[skip_serializing_none]
#[derive(Debug, Clone, Default, Serialize)]
pub struct TradeVolumeQuery {
    /// Pairs whose fee tiers to include.
    #[serde(skip_serializing_if = "FeePairs::is_empty")]
    pub pair: FeePairs,
    /// Asks for every tier of each requested pair, in `schedules`.
    pub fee_schedule: Option<bool>,
    pub rebase_multiplier: Option<RebaseMultiplier>,
}

/// 30-day volume and the fee tier it buys per pair. The tiers publish as sent,
/// nulls included; only the headline volume and its currency are normalised.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeVolume {
    pub asset_class: Option<AssetClass>,
    pub inputs: Option<TradeVolumeInputs>,
    pub fees: Option<KeyedRows<String, FeeTierStatus>>,
    pub fees_maker: Option<KeyedRows<String, FeeTierStatus>>,
    /// Present only when the query set `fee_schedule`.
    pub schedules: Option<Vec<PairFeeSchedule>>,
    pub currency: Asset,
    #[serde(with = "crate::decimal::number")]
    pub volume: Decimal,
}

/// Every tier of one pair's schedule, lowest first. `pair` is Kraken's pair
/// key, the one `fees` uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairFeeSchedule {
    pub pair: String,
    pub class: AssetClass,
    pub tiers: Vec<FeeScheduleTier>,
}

/// One tier: its rates in percent and the thresholds that reach it, any one of
/// which is enough. `active` is set on the account's current tier only.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeScheduleTier {
    #[serde(with = "crate::decimal::string")]
    pub maker_fee: Decimal,
    #[serde(with = "crate::decimal::string")]
    pub taker_fee: Decimal,
    #[serde(default, with = "crate::decimal::string::option")]
    pub min_spot_volume: Option<Decimal>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub min_futures_volume: Option<Decimal>,
    #[serde(default, with = "crate::decimal::string::option")]
    pub min_assets_on_platform: Option<Decimal>,
    pub active: Option<bool>,
}

/// What the volume figure is built from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeVolumeInputs {
    #[serde(with = "crate::decimal::string")]
    pub domain_spot_volume_30d: Decimal,
    #[serde(with = "crate::decimal::string")]
    pub domain_futures_volume_30d: Decimal,
    #[serde(with = "crate::decimal::string")]
    pub domain_assets_on_platform: Decimal,
}

/// A pair's current fee and the next tier, in percent. `next*` is null at the
/// top tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeTierStatus {
    #[serde(with = "crate::decimal::string")]
    pub fee: Decimal,
    #[serde(with = "crate::decimal::string")]
    pub minfee: Decimal,
    #[serde(with = "crate::decimal::string")]
    pub maxfee: Decimal,
    #[serde(default, with = "crate::decimal::string::option")]
    pub nextfee: Option<Decimal>,
    #[serde(with = "crate::decimal::string")]
    pub tiervolume: Decimal,
    #[serde(default, with = "crate::decimal::string::option")]
    pub nextvolume: Option<Decimal>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::decimal::string::option"
    )]
    pub tierfuturesvolume: Option<Decimal>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::decimal::string::option"
    )]
    pub nextfuturesvolume: Option<Decimal>,
}

impl Sealed for TradeVolumeQuery {}
impl Endpoint for TradeVolumeQuery {
    const PATH: &'static str = "TradeVolume";
    type Access = Private;
    type Response = TradeVolume;

    fn delivery(&self) -> Delivery {
        Delivery::Retryable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::envelope::decode_fixture;

    #[test]
    fn the_top_tier_publishes_its_null_next_fee() {
        let volume: TradeVolume = decode_fixture("TradeVolume.json").unwrap();
        assert_eq!(volume.currency.as_str(), "USD");
        let published = serde_json::to_value(&volume).unwrap();
        assert!(published["fees"]["XXBTZUSD"]["nextfee"].is_null());
    }

    /// Captured 2026-11-18 with `fee_schedule: true`; account inputs rounded.
    #[test]
    fn a_schedule_reply_decodes_every_tier_and_a_maker_rebate() {
        let volume: TradeVolume = decode_fixture("TradeVolume-schedules.json").unwrap();
        let schedules = volume.schedules.unwrap();
        let btc = schedules.iter().find(|s| s.pair == "XXBTZUSD").unwrap();
        assert_eq!(btc.class, AssetClass::Forex);
        assert_eq!(btc.tiers.len(), 17);
        let active: Vec<_> = btc
            .tiers
            .iter()
            .filter(|t| t.active == Some(true))
            .collect();
        assert_eq!(active.len(), 1);
        assert_eq!(
            active[0].min_assets_on_platform,
            Some(Decimal::new(600_000, 0))
        );
        let makers = volume.fees_maker.unwrap();
        let rebate = makers.get(&"AAPLxUSD".to_owned()).unwrap();
        assert!(rebate.fee.is_sign_negative());
    }
}
