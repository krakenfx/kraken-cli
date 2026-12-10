//! Not in the SDK, which resolves Kraken's pair keys through `AssetPairs`: an
//! offline reader of the pair spellings Kraken takes and returns.

use crate::{AssetCode, Symbol, SymbolError, asset::is_legacy_code};
use kraken_core::PairVenue;
use std::str::FromStr;

/// A slashless pair splits before the first of these it ends with, so a quote
/// that ends another (`USD` in `USDT`) comes after it.
const KNOWN_QUOTES: &[&str] = &[
    "USDT", "USDC", "USD", "EUR", "GBP", "CAD", "AUD", "JPY", "CHF", "ETH", "BTC", "DAI",
];

/// Kraken's spelling of BTC in its altnames (`XBTUSD`, `ETHXBT`).
const XBT: &str = "XBT";

/// Kraken's legacy asset codes are four letters (`XXBT`, `ZUSD`).
const LEGACY_CODE_LEN: usize = 4;

/// A pair as Kraken spells it (`XBTUSD`, `XXBTZUSD`, `xtz/usd`) and the
/// [`Symbol`] it names. Requests and journals carry [`VenuePair::venue`], so
/// they keep the caller's spelling for unqualified pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenuePair {
    venue: String,
    symbol: Symbol,
}

impl VenuePair {
    /// The uppercase REST spelling without its slash. Qualified pairs use
    /// the venue's altname for each leg.
    #[must_use]
    pub fn venue(&self) -> &str {
        &self.venue
    }

    /// The venue key for a qualified input. Malformed input passes through
    /// so the venue can report it. Unqualified inputs have no venue key here.
    #[must_use]
    pub fn qualified_rest_name(pair: &str) -> Option<String> {
        PairVenue::split_qualified(pair)?;
        Some(
            pair.parse::<Self>()
                .map_or_else(|_| pair.to_owned(), |pair| pair.venue),
        )
    }

    #[must_use]
    pub fn symbol(&self) -> &Symbol {
        &self.symbol
    }
}

impl FromStr for VenuePair {
    type Err = SymbolError;

    fn from_str(pair: &str) -> Result<Self, Self::Err> {
        let unknown = || SymbolError::UnknownPair(pair.to_owned());
        let upper = pair.to_uppercase();
        let (market, venue) = PairVenue::split_qualified(&upper)
            .unwrap_or((upper.as_str(), PairVenue::International));
        let (base, quote) = match market.split_once('/') {
            Some(legs) => legs,
            None => split_slashless(market).ok_or_else(unknown)?,
        };
        if base.is_empty() || quote.is_empty() || quote.contains('/') {
            return Err(unknown());
        }
        let symbol = Symbol::from_codes(
            &AssetCode::from_wire(base),
            &AssetCode::from_wire(quote),
            venue,
        );
        let venue = match venue {
            PairVenue::International => upper.replace('/', ""),
            PairVenue::BitnomialExchange => {
                format!(
                    "{}{}{}",
                    altname_leg(base),
                    altname_leg(quote),
                    venue.suffix()
                )
            }
        };
        Ok(Self { venue, symbol })
    }
}

fn altname_leg(leg: &str) -> &str {
    match leg {
        "BTC" => XBT,
        other => other,
    }
}

impl From<VenuePair> for Symbol {
    fn from(pair: VenuePair) -> Self {
        pair.symbol
    }
}

/// A slashless pair's legs: Kraken's legacy key of two four-letter codes
/// (`XXBTZUSD`, `USDTZUSD`), else the base before the quote it ends with. Only
/// known codes make a legacy key, so `XTZUSD` stays Tezos.
fn split_slashless(pair: &str) -> Option<(&str, &str)> {
    if pair.len() == 2 * LEGACY_CODE_LEN
        && let Some((base, quote)) = pair.split_at_checked(LEGACY_CODE_LEN)
        && is_legacy_code(quote)
        && (is_legacy_code(base) || KNOWN_QUOTES.contains(&base))
    {
        return Some((base, quote));
    }
    KNOWN_QUOTES
        .iter()
        .chain(&[XBT])
        .find(|quote| pair.len() > quote.len() && pair.ends_with(*quote))
        .and_then(|quote| pair.split_at_checked(pair.len() - quote.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(pair: &str) -> VenuePair {
        pair.parse().unwrap_or_else(|err| panic!("{pair}: {err}"))
    }

    fn legs(pair: &str) -> (String, String) {
        let symbol = Symbol::from(read(pair));
        (symbol.base().to_owned(), symbol.quote().to_owned())
    }

    #[test]
    fn the_venue_spelling_is_the_caller_s_uppercased_without_its_slash() {
        for (pair, venue, symbol) in [
            ("eth/usd", "ETHUSD", "ETH/USD"),
            ("XBTUSD", "XBTUSD", "BTC/USD"),
            ("XXBTZUSD", "XXBTZUSD", "BTC/USD"),
            ("xxdgzusd", "XXDGZUSD", "DOGE/USD"),
            ("XDGUSD", "XDGUSD", "DOGE/USD"),
        ] {
            let read = read(pair);
            assert_eq!(
                (read.venue(), read.symbol().as_str()),
                (venue, symbol),
                "{pair}"
            );
        }
    }

    #[test]
    fn retail_aliases_share_a_market_and_settle_in_the_unqualified_assets() {
        for spelling in ["XBTUSD:BTNL", "xbt/usd:btnl", "BTC/USD:BTNL", "BTCUSD:BTNL"] {
            let pair = read(spelling);
            assert_eq!(pair.venue(), "XBTUSD:BTNL");
            assert_eq!(pair.symbol().as_str(), "BTC/USD:BTNL");
            assert_eq!(
                (pair.symbol().base(), pair.symbol().quote()),
                ("BTC", "USD")
            );
            assert_ne!(pair.symbol(), read("XBTUSD").symbol());
        }
    }

    #[test]
    fn a_slashless_pair_splits_before_its_known_quote() {
        for (pair, base, quote) in [
            ("solusd", "SOL", "USD"),
            ("BTCUSDT", "BTC", "USDT"),
            ("USDCUSD", "USDC", "USD"),
            ("SOLETH", "SOL", "ETH"),
        ] {
            assert_eq!(legs(pair), (base.to_owned(), quote.to_owned()), "{pair}");
        }
    }

    #[test]
    fn an_unsplittable_pair_names_itself_and_the_slash_form() {
        let err = "XYZABC".parse::<VenuePair>().unwrap_err();
        assert_eq!(
            err.to_string(),
            "Unknown pair 'XYZABC'. Use slash format (e.g., BTC/USD) for uncommon pairs."
        );
        for pair in ["BTC/", "BTC//USD", "ETH/USD/"] {
            assert_eq!(
                pair.parse::<VenuePair>(),
                Err(SymbolError::UnknownPair(pair.into())),
                "{pair}"
            );
        }
    }

    /// Regression: the old split at a `ZUSD` suffix read `XTZUSD` as `T/USD`.
    #[test]
    fn a_base_ending_in_z_keeps_its_z() {
        for (pair, base) in [
            ("XTZUSD", "XTZ"),
            ("XTZ/USD", "XTZ"),
            ("CHZ/USD", "CHZ"),
            ("REZUSD", "REZ"),
        ] {
            assert_eq!(legs(pair), (base.to_owned(), "USD".to_owned()), "{pair}");
        }
    }

    #[test]
    fn a_legacy_pair_key_splits_between_its_two_codes() {
        for (pair, base, quote) in [
            ("XXBTZUSD", "BTC", "USD"),
            ("XETHXXBT", "ETH", "BTC"),
            ("ZEURZUSD", "EUR", "USD"),
            ("XXRPZUSD", "XRP", "USD"),
            ("USDTZUSD", "USDT", "USD"),
        ] {
            assert_eq!(legs(pair), (base.to_owned(), quote.to_owned()), "{pair}");
        }
    }

    #[test]
    fn legacy_codes_read_as_their_modern_codes() {
        for (pair, base, quote) in [
            ("XBT/USD", "BTC", "USD"),
            ("XXDG/USD", "DOGE", "USD"),
            ("XDG/USD", "DOGE", "USD"),
            ("ETH/XBT", "ETH", "BTC"),
            ("ETHXBT", "ETH", "BTC"),
        ] {
            assert_eq!(legs(pair), (base.to_owned(), quote.to_owned()), "{pair}");
        }
    }

    /// Regression: `XRP/RLUSD` was split at its `USD` suffix and booked
    /// `XRPRL`.
    #[test]
    fn a_slashed_pair_splits_at_its_slash_whatever_its_quote() {
        assert_eq!(legs("XRP/RLUSD"), ("XRP".to_owned(), "RLUSD".to_owned()));
    }

    proptest::proptest! {
        #[test]
        fn a_slashed_pair_of_a_supported_quote_round_trips(
            base in "[A-Z][A-Z0-9]{0,7}",
            quote in proptest::sample::select(KNOWN_QUOTES),
        ) {
            let parsed = legs(&format!("{base}/{quote}"));
            let modern = AssetCode::from_wire(&base);
            proptest::prop_assert_eq!(parsed.0.as_str(), modern.as_str());
            proptest::prop_assert_eq!(parsed.1.as_str(), quote);
            proptest::prop_assert_eq!(legs(&format!("{}/{}", parsed.0, parsed.1)), parsed);
        }
    }
}
