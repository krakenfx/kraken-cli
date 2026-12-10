//! What a spot paper fill pays: the maker rate on a resting limit order, the
//! taker rate on a market order or a limit that crosses the book when placed.

use crate::Rate;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Deserializer, Serialize};

/// The one rate paper charged on every fill before the rate was journaled.
const PRE_RATE_JOURNAL_FEE_RATE: Rate = Rate::from_const(dec!(0.0026));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FeeRatesWire")]
pub struct FeeRates {
    #[serde(rename = "maker_fee_rate")]
    maker: Rate,
    #[serde(rename = "taker_fee_rate")]
    taker: Rate,
}

impl FeeRates {
    /// Historical simulator terms for journals without a funding epoch and
    /// the simulator fields of live allocation manifests.
    pub const DEFAULT: Self = Self::new(
        Rate::from_const(dec!(0.0040)),
        Rate::from_const(dec!(0.0080)),
    );

    pub const fn new(maker: Rate, taker: Rate) -> Self {
        Self { maker, taker }
    }

    /// One rate for both roles, as 0.5.x charged it.
    pub const fn flat(rate: Rate) -> Self {
        Self::new(rate, rate)
    }

    pub const fn maker(self) -> Rate {
        self.maker
    }

    pub const fn taker(self) -> Rate {
        self.taker
    }

    /// What a resting limit order pays on `notional` when it fills: it made
    /// the liquidity, so the maker rate. Its hold reserves the same fee.
    pub fn resting_fee(self, notional: Decimal) -> Decimal {
        self.maker.fee_on(notional)
    }
}

/// Both spellings a stored account has used: 0.5.x wrote one `fee_rate`.
#[derive(Deserialize)]
struct FeeRatesWire {
    maker_fee_rate: Option<Rate>,
    taker_fee_rate: Option<Rate>,
    fee_rate: Option<Rate>,
}

impl TryFrom<FeeRatesWire> for FeeRates {
    type Error = &'static str;

    fn try_from(wire: FeeRatesWire) -> Result<Self, Self::Error> {
        match (wire.maker_fee_rate, wire.taker_fee_rate, wire.fee_rate) {
            (Some(maker), Some(taker), None) => Ok(Self::new(maker, taker)),
            (None, None, Some(rate)) => Ok(Self::flat(rate)),
            _ => {
                Err("give maker_fee_rate and taker_fee_rate together, or the one fee_rate of 0.5.x")
            }
        }
    }
}

/// An epoch's rates as its journal records them: an epoch older than the
/// rate field was charged the one rate paper had then.
pub(super) fn journaled<'de, D: Deserializer<'de>>(deserializer: D) -> Result<FeeRates, D::Error> {
    let wire = FeeRatesWire::deserialize(deserializer)?;
    if (wire.maker_fee_rate, wire.taker_fee_rate, wire.fee_rate) == (None, None, None) {
        return Ok(FeeRates::flat(PRE_RATE_JOURNAL_FEE_RATE));
    }
    FeeRates::try_from(wire).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Result<FeeRates, serde_json::Error> {
        serde_json::from_str(json)
    }

    fn rate(value: Decimal) -> Rate {
        Rate::try_from(value).unwrap()
    }

    #[test]
    fn a_0_5_x_rate_charges_both_roles() {
        let fees = read(r#"{"fee_rate":"0.001"}"#).unwrap();
        assert_eq!(fees, FeeRates::flat(rate(dec!(0.001))));
    }

    #[test]
    fn an_epoch_older_than_the_rate_field_keeps_the_rate_it_was_charged() {
        let rates = journaled(&mut serde_json::Deserializer::from_str("{}")).unwrap();
        assert_eq!(rates, FeeRates::flat(rate(dec!(0.0026))));
    }

    #[test]
    fn no_rate_half_a_pair_or_both_spellings_is_refused() {
        for json in [
            "{}",
            r#"{"maker_fee_rate":"0.004"}"#,
            r#"{"taker_fee_rate":"0.008","fee_rate":"0.001"}"#,
            r#"{"maker_fee_rate":"0.004","taker_fee_rate":"0.008","fee_rate":"0.001"}"#,
        ] {
            assert!(read(json).is_err(), "{json}");
        }
    }

    #[test]
    fn the_two_rates_write_under_their_own_names() {
        let json = serde_json::to_string(&FeeRates::DEFAULT).unwrap();
        assert_eq!(
            json,
            r#"{"maker_fee_rate":"0.0040","taker_fee_rate":"0.0080"}"#
        );
        assert_eq!(read(&json).unwrap(), FeeRates::DEFAULT);
    }
}
