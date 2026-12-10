//! The SDK's trading pair newtype.

use crate::{AssetCode, Legs, SymbolError, VenuePair, asset::is_tokenized_code, trade::Side};
use kraken_core::PairVenue;
use std::{borrow::Borrow, fmt};

/// Modern `BASE/QUOTE` trading pair (`BTC/USD`). [`Symbol::new`] refuses legacy
/// forms; [`Symbol::from_wire`] keeps a wire market qualifier (`BTC/USD:BTNL`)
/// distinct from its settlement assets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(String);

impl Symbol {
    /// Each leg follows [`AssetCode::new`], so `BTCUSD` and `XBT/USD` are
    /// refused.
    pub fn new(wire: impl Into<String>) -> Result<Self, SymbolError> {
        let wire = wire.into();
        if wire.is_empty() {
            return Err(SymbolError::Empty);
        }
        let Some((base, quote)) = wire.split_once('/') else {
            return Err(if wire.starts_with("XX") || wire.starts_with("ZZ") {
                SymbolError::LegacyPrefix
            } else {
                SymbolError::MissingSeparator
            });
        };
        Ok(Self::from_codes(
            &AssetCode::new(base)?,
            &AssetCode::new(quote)?,
            PairVenue::International,
        ))
    }

    /// Not in the SDK: Kraken's spellings, legacy and slashless ones included,
    /// as [`VenuePair`] reads them.
    pub fn from_wire(raw: &str) -> Result<Self, SymbolError> {
        raw.parse::<VenuePair>().map(Self::from)
    }

    pub(crate) fn from_codes(base: &AssetCode, quote: &AssetCode, venue: PairVenue) -> Self {
        Self(format!("{base}/{quote}{}", venue.suffix()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_tokenized(&self) -> bool {
        is_tokenized_code(self.base())
    }

    /// Not in the SDK, nor is [`Symbol::quote`]: the CLI books each leg.
    #[must_use]
    pub fn base(&self) -> &str {
        self.split().0
    }

    #[must_use]
    pub fn quote(&self) -> &str {
        self.split().1
    }

    /// Not in the SDK: this pair as an order on `side` books it.
    #[must_use]
    pub fn legs(&self, side: Side) -> Legs<'_> {
        let (base, quote) = self.split();
        Legs::new(side, base, quote)
    }

    /// Every constructor joins two legs with `/`.
    fn split(&self) -> (&str, &str) {
        let market = PairVenue::split_qualified(&self.0).map_or(self.as_str(), |(pair, _)| pair);
        market.split_once('/').unwrap_or_default()
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Not in the SDK: a map keyed by `Symbol` looks up a `BASE/QUOTE` string.
impl Borrow<str> for Symbol {
    fn borrow(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_refuses_a_concatenated_pair_and_names_a_legacy_one() {
        assert_eq!(Symbol::new("BTCUSD"), Err(SymbolError::MissingSeparator));
        assert_eq!(Symbol::new("XXBTZUSD"), Err(SymbolError::LegacyPrefix));
    }

    #[test]
    fn new_refuses_a_legacy_leg() {
        assert_eq!(Symbol::new("XBT/USD"), Err(SymbolError::LegacyPrefix));
        assert_eq!(Symbol::new("BTC/"), Err(SymbolError::Empty));
    }

    #[test]
    fn new_keeps_an_xstock_base() {
        let symbol = Symbol::new("AAPLx/usd").unwrap();
        assert_eq!(symbol.as_str(), "AAPLx/USD");
        assert!(symbol.is_tokenized());
        assert!(!Symbol::new("AAPLX/USD").unwrap().is_tokenized());
    }

    #[test]
    fn legs_split_at_the_first_slash() {
        let symbol = Symbol::from_wire("XRP/RLUSD").unwrap();
        assert_eq!((symbol.base(), symbol.quote()), ("XRP", "RLUSD"));
    }
}
