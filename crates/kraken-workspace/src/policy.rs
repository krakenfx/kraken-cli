//! Account permission policy, enforced locally before orders reach a backend.

use crate::{
    Result, WorkspaceError,
    manifest::{WorkspaceManifest, WorkspaceMode},
};
use kraken_types::trade::Price;
use rust_decimal::Decimal;

/// Canonicalize an allow-list: every entry through the engine's pair grammar
/// (so `BTC/USD`, `btcusd`, and `XBTUSD` are one entry), deduped and sorted.
/// An explicit empty list stays empty — that is deny-all, not unrestricted.
pub fn canonicalize_pairs(pairs: &[String]) -> Result<Vec<String>> {
    let mut canonical = pairs
        .iter()
        .map(|pair| canonical_pair(pair))
        .collect::<Result<Vec<_>>>()?;
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

/// One pair in policy form (`BASE/QUOTE`), via the engine's grammar so venue
/// aliases collapse (XBT → BTC) and the check can never disagree with fills.
pub(crate) fn canonical_pair(pair: &str) -> Result<String> {
    Ok(kraken_types::Symbol::from_wire(pair)?.to_string())
}

/// Pair permission over a policy-form pair. `None` = unrestricted; an
/// explicit empty list = deny-all.
pub fn ensure_pair_allowed(manifest: &WorkspaceManifest, canonical_pair: &str) -> Result<()> {
    let Some(allowed) = &manifest.allowed_pairs else {
        return Ok(());
    };
    if allowed.iter().any(|pair| pair == canonical_pair) {
        return Ok(());
    }
    Err(WorkspaceError::PairNotAllowed {
        pair: canonical_pair.to_string(),
        workspace: manifest.name.clone(),
        allowed: if allowed.is_empty() {
            "none (deny-all)".to_string()
        } else {
            allowed.join(", ")
        },
    })
}

/// The absolute price a `mode` ledger books an order at, `None` at the
/// market. Kraken prices `+10` off the last trade, so it is not the 10 a funds
/// check or a fill would use.
pub fn ledger_price(mode: WorkspaceMode, price: Option<Price>) -> Result<Option<Decimal>> {
    price
        .map(|price| {
            price
                .absolute()
                .ok_or_else(|| WorkspaceError::RelativePrice {
                    price: price.to_rest_form(),
                    mode,
                })
        })
        .transpose()
}

/// Both public modes are valid workspace contracts.
pub fn ensure_mode_creatable(_mode: WorkspaceMode, _name: &str) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use rust_decimal_macros::dec;

    fn manifest(allowed_pairs: Option<Vec<String>>) -> WorkspaceManifest {
        WorkspaceManifest {
            workspace_version: crate::WORKSPACE_VERSION.to_string(),
            cli_version: "0.0.0-test".to_string(),
            name: "scalper".to_string(),
            capital: dec!(1000),
            currency: "USD".to_string(),
            mode: WorkspaceMode::Paper,
            fees: kraken_paper::spot::FeeRates::DEFAULT,
            slippage_rate: dec!(0),
            allowed_pairs,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn pair_allowed_when_no_allowlist_is_set() {
        assert!(ensure_pair_allowed(&manifest(None), "SOL/USD").is_ok());
    }

    #[test]
    fn explicit_empty_allowlist_denies_all_pairs() {
        let err = ensure_pair_allowed(&manifest(Some(Vec::new())), "BTC/USD")
            .expect_err("deny-all must refuse");
        assert_eq!(err.category(), kraken_core::ErrorCategory::Validation);
        assert!(err.to_string().contains("deny-all"), "{err}");
    }

    #[test]
    fn pair_check_canonicalizes_before_comparing() {
        // XBTUSD, btcusd, and BTC/USD are one pair in policy form.
        let allowed = canonicalize_pairs(&["xbtusd".to_string(), "BTC/USD".to_string()])
            .expect("canonicalize");
        assert_eq!(allowed, vec!["BTC/USD".to_string()], "aliases collapse");
        let subject = manifest(Some(allowed));
        assert!(ensure_pair_allowed(&subject, &canonical_pair("btcusd").expect("valid")).is_ok());
        assert!(ensure_pair_allowed(&subject, &canonical_pair("ETH/USD").expect("valid")).is_err());
    }

    /// Regression: a manifest written while `XDG/USD` was canonical refused
    /// every DOGE order once the pair read as `DOGE/USD`.
    #[test]
    fn a_stored_allowlist_reads_in_todays_canonical_form() {
        let mut stored = serde_json::to_value(manifest(None)).expect("serialize");
        stored["allowed_pairs"] = serde_json::json!(["XDG/USD", "not a pair"]);
        let read: WorkspaceManifest = serde_json::from_value(stored).expect("deserialize");
        assert!(ensure_pair_allowed(&read, &canonical_pair("DOGE/USD").expect("valid")).is_ok());
        assert_eq!(
            read.allowed_pairs,
            Some(vec!["DOGE/USD".to_string(), "not a pair".to_string()])
        );
    }

    #[test]
    fn retail_and_international_allowlists_are_separate() {
        for (allowed, equivalent, denied) in [
            ("XBTUSD:BTNL", "XBT/USD:BTNL", "XBTUSD"),
            ("XBTUSD", "BTC/USD", "XBTUSD:BTNL"),
        ] {
            let pairs = canonicalize_pairs(&[allowed.to_string()]).expect("valid allowlist");
            let subject = manifest(Some(pairs));
            assert!(ensure_pair_allowed(&subject, &canonical_pair(equivalent).unwrap()).is_ok());
            assert!(ensure_pair_allowed(&subject, &canonical_pair(denied).unwrap()).is_err());
        }
    }

    /// Regression: `XTZ/USD` was stored as `T/USD`, which admitted Threshold.
    #[test]
    fn a_tezos_allowlist_admits_tezos_not_threshold() {
        let allowed = canonicalize_pairs(&["XTZ/USD".to_string()]).expect("canonicalize");
        assert_eq!(allowed, vec!["XTZ/USD".to_string()]);
        let subject = manifest(Some(allowed));
        assert!(ensure_pair_allowed(&subject, &canonical_pair("XTZUSD").expect("valid")).is_ok());
        assert!(ensure_pair_allowed(&subject, &canonical_pair("TUSD").expect("valid")).is_err());
    }

    /// Kraken prices `+10` off the last trade: read as 10, one BTC would pass
    /// a 100 USD allocation.
    #[test]
    fn a_relative_price_is_refused_naming_the_mode() {
        let relative: Price = "+2%".parse().expect("a percent offset");
        let err = ledger_price(WorkspaceMode::Paper, Some(relative)).expect_err("uncostable");
        assert_eq!(
            err.to_string(),
            "Price '+2%' is relative to the last trade, so a paper workspace cannot check its \
             cost; give an absolute price"
        );
        assert_eq!(err.category(), kraken_core::ErrorCategory::Validation);
    }

    #[test]
    fn live_mode_is_creatable() {
        ensure_mode_creatable(WorkspaceMode::Live, "scalper").expect("live is valid");
    }
}
