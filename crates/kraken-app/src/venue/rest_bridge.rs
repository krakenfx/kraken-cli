//! Argument values → REST request values that more than one namespace sends.
//!
//! Free functions rather than `From` impls: both sides are foreign to this
//! crate, so the orphan rule forbids the trait.

use kraken_contract::value_types as arg;
use kraken_rest::{futures, spot};

pub(crate) fn asset_class(class: arg::AssetClass) -> spot::AssetClass {
    match class {
        arg::AssetClass::Currency => spot::AssetClass::Currency,
        arg::AssetClass::TokenizedAsset => spot::AssetClass::TokenizedAsset,
        arg::AssetClass::Forex => spot::AssetClass::Forex,
    }
}

/// The class a pair endpoint is asked for. Currency is sent as no class.
pub(crate) fn pair_class(class: arg::AssetClass) -> Option<spot::PairClass> {
    match class {
        arg::AssetClass::Currency => None,
        arg::AssetClass::TokenizedAsset => Some(spot::PairClass::TokenizedAsset),
        arg::AssetClass::Forex => Some(spot::PairClass::Forex),
    }
}

pub(crate) fn rebase(opts: &arg::RebaseOpts) -> Option<spot::RebaseMultiplier> {
    opts.rebase_multiplier.map(rebase_multiplier)
}

fn rebase_multiplier(multiplier: arg::RebaseMultiplier) -> spot::RebaseMultiplier {
    match multiplier {
        arg::RebaseMultiplier::Rebased => spot::RebaseMultiplier::Rebased,
        arg::RebaseMultiplier::Base => spot::RebaseMultiplier::Base,
    }
}

/// A value bound for a Futures request path, refused when it could reach
/// another path.
pub(crate) fn segment(
    what: &'static str,
    value: String,
) -> crate::errors::Result<futures::PathSegment> {
    futures::PathSegment::new(what, value)
        .map_err(|e| crate::errors::KrakenError::Validation(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arg::CliWire as _;
    use clap::ValueEnum as _;

    /// A filter reaches the venue spelled exactly as the CLI documents it.
    #[test]
    fn argument_and_request_values_share_a_wire_form() {
        for class in arg::AssetClass::value_variants() {
            assert_eq!(
                serde_json::to_value(asset_class(*class)).expect("serialize"),
                class.as_wire()
            );
            let unnamed = matches!(class, arg::AssetClass::Currency);
            assert_eq!(
                pair_class(*class).map(|class| serde_json::to_value(class).expect("serialize")),
                (!unnamed).then(|| class.as_wire().into())
            );
        }
        for multiplier in arg::RebaseMultiplier::value_variants() {
            assert_eq!(
                serde_json::to_value(rebase_multiplier(*multiplier)).expect("serialize"),
                multiplier.as_wire()
            );
        }
    }
}
