//! The SDK's asset code newtype.

use crate::{SymbolError, VenuePair};
use std::{borrow::Borrow, fmt, str::FromStr};

/// Kraken's legacy codes and altnames, each with the display code
/// `Assets?assetVersion=1` names it by. A table, not a prefix strip: XTZ, XRP
/// and ZEC are modern codes.
const LEGACY_CODES: &[(&str, &str)] = &[
    ("XXBT", "BTC"),
    ("XBT", "BTC"),
    ("XETC", "ETC"),
    ("XETH", "ETH"),
    ("XLTC", "LTC"),
    ("XMLN", "MLN"),
    ("XREP", "REP"),
    ("XXDG", "DOGE"),
    ("XDG", "DOGE"),
    ("XXLM", "XLM"),
    ("XXMR", "XMR"),
    ("XXRP", "XRP"),
    ("XZEC", "ZEC"),
    ("ZARS", "ARS"),
    ("ZAUD", "AUD"),
    ("ZCAD", "CAD"),
    ("ZCLP", "CLP"),
    ("ZCOP", "COP"),
    ("ZDKK", "DKK"),
    ("ZEUR", "EUR"),
    ("ZGBP", "GBP"),
    ("ZGEL", "GEL"),
    ("ZGHS", "GHS"),
    ("ZJPY", "JPY"),
    ("ZLKR", "LKR"),
    ("ZMXN", "MXN"),
    ("ZPLN", "PLN"),
    ("ZSEK", "SEK"),
    ("ZUGX", "UGX"),
    ("ZUSD", "USD"),
    ("ZVND", "VND"),
    ("ZXOF", "XOF"),
    ("KFEE", "FEE"),
];

/// Modern asset code (`BTC`, `AAPLx`): [`AssetCode::new`] validates input,
/// [`AssetCode::from_wire`] reads Kraken's own codes. xStocks keep their case.
/// Not in the SDK: `XDG` is a legacy code here, as Kraken's display code for
/// it is `DOGE`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct AssetCode(String);

impl AssetCode {
    pub fn new(code: impl Into<String>) -> Result<Self, SymbolError> {
        let mut code = code.into();
        if code.is_empty() {
            return Err(SymbolError::Empty);
        }
        if is_tokenized_code(&code) {
            return Ok(Self(code));
        }
        if !code.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(SymbolError::NonAlphanumeric);
        }
        code.make_ascii_uppercase();
        if is_legacy_code(&code) {
            return Err(SymbolError::LegacyPrefix);
        }
        Ok(Self(code))
    }

    /// `raw` in its modern form (`XXBT` and `XBT` are BTC); any other code
    /// passes through as written. Crate-private in the SDK; the CLI reads venue
    /// balances and workspace currencies with it.
    pub fn from_wire(raw: &str) -> Self {
        Self(normalise_asset(raw).to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AssetCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for AssetCode {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for AssetCode {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for AssetCode {
    type Error = SymbolError;

    fn try_from(code: &str) -> Result<Self, Self::Error> {
        Self::new(code)
    }
}

impl FromStr for AssetCode {
    type Err = SymbolError;

    fn from_str(code: &str) -> Result<Self, Self::Err> {
        Self::new(code)
    }
}

/// Not in the SDK: balances and journals key assets by `String`.
impl From<AssetCode> for String {
    fn from(code: AssetCode) -> Self {
        code.0
    }
}

/// Not in the SDK: `deserialize_with` for a code a file stored while an older
/// code was canonical, read under today's (`XDG` as `DOGE`), so state an
/// earlier build wrote keys the balances today's books.
pub fn current_code<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    <String as serde::Deserialize>::deserialize(d).map(|code| AssetCode::from_wire(&code).into())
}

/// `code` in its modern form; any other code passes through. Case-insensitive,
/// as venue keys and typed currencies arrive in either case. Crate-private in
/// the SDK; kraken-rest decodes venue keys with it, so the CLI has one table.
pub fn normalise_asset(code: &str) -> &str {
    LEGACY_CODES
        .iter()
        .find(|(legacy, _)| legacy.eq_ignore_ascii_case(code))
        .map_or(code, |&(_, modern)| modern)
}

/// Not in the SDK: a slash pair with each legacy leg in its modern form
/// (`XBT/USD` to `BTC/USD`). Every other leg keeps its case, so `AAPLx`
/// stays an xStocks code. Venue-qualified aliases keep their venue's REST
/// spelling (`XBT/USD:BTNL` to `XBTUSD:BTNL`).
#[must_use]
pub fn normalise_slash_pair(typed: &str) -> String {
    if let Some(key) = VenuePair::qualified_rest_name(typed) {
        return key;
    }
    match typed.split_once('/') {
        Some((base, quote)) => format!("{}/{}", normalise_asset(base), normalise_asset(quote)),
        None => typed.to_owned(),
    }
}

pub(crate) fn is_legacy_code(code: &str) -> bool {
    normalise_asset(code) != code
}

/// Not in the SDK: whether one of Kraken's own pair keys (`AAPLxUSD`) names an
/// xStocks pair. Kraken spells only xStocks codes with a lowercase letter, the
/// rule [`AssetCode`] reads xStocks codes by. Not for user input, which may be
/// in any case.
#[must_use]
pub fn is_tokenized_key(key: &str) -> bool {
    key.bytes().any(|byte| byte.is_ascii_lowercase())
}

/// The xStocks shape (`AAPLx`, `BRK.Bx`): no currency code has a lowercase
/// letter, so the shape alone classifies.
pub(crate) fn is_tokenized_code(code: &str) -> bool {
    let Some(body) = code.strip_suffix('x') else {
        return false;
    };
    let is_segment = |segment: &str| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    };
    body.starts_with(|c: char| c.is_ascii_uppercase()) && body.split('.').all(is_segment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_code_reads_under_todays_and_keeps_an_xstock_s_case() {
        let read = |stored: &str| current_code(serde_json::Value::from(stored)).unwrap();
        assert_eq!(read("XDG"), "DOGE");
        assert_eq!(read("AAPLx"), "AAPLx");
    }

    #[test]
    fn a_slash_pair_rewrites_only_its_legacy_legs() {
        for (typed, modern) in [
            ("XBT/USD", "BTC/USD"),
            ("xbt/usd", "BTC/usd"),
            ("ETH/XXBT", "ETH/BTC"),
            ("AAPLx/USD", "AAPLx/USD"),
            ("XBTUSD", "XBTUSD"),
            ("xbt/usd:btnl", "XBTUSD:BTNL"),
            ("XBTUSD:BTNL", "XBTUSD:BTNL"),
            ("BTC/USD:BTNL", "XBTUSD:BTNL"),
            ("ETH/BTC:BTNL", "ETHXBT:BTNL"),
            ("BTCP/USD:BTNL", "BTCPUSD:BTNL"),
            ("BTCx/USD", "BTCx/USD"),
            ("XBT//USD:BTNL", "XBT//USD:BTNL"),
            ("/USD:BTNL", "/USD:BTNL"),
            ("XBT/:BTNL", "XBT/:BTNL"),
        ] {
            assert_eq!(normalise_slash_pair(typed), modern, "{typed}");
        }
    }

    #[test]
    fn new_refuses_a_legacy_code_in_any_case() {
        for legacy in ["XXBT", "XBT", "ZUSD", "zusd", "XXDG", "XDG"] {
            assert_eq!(
                AssetCode::new(legacy),
                Err(SymbolError::LegacyPrefix),
                "{legacy}"
            );
        }
    }

    #[test]
    fn new_keeps_modern_codes_that_start_with_x_or_z() {
        for code in ["XTZ", "XRP", "ZEC", "1INCH"] {
            assert_eq!(AssetCode::new(code).unwrap().as_str(), code);
        }
    }

    #[test]
    fn new_keeps_an_xstock_verbatim_and_uppercases_the_rest() {
        assert_eq!(AssetCode::new("AAPLx").unwrap().as_str(), "AAPLx");
        assert_eq!(AssetCode::new("BRK.Bx").unwrap().as_str(), "BRK.Bx");
        assert_eq!(AssetCode::new("btc").unwrap().as_str(), "BTC");
    }

    #[test]
    fn new_refuses_punctuation_outside_an_xstock() {
        assert_eq!(AssetCode::new("BTC.F"), Err(SymbolError::NonAlphanumeric));
        assert_eq!(AssetCode::new(""), Err(SymbolError::Empty));
    }

    #[test]
    fn from_wire_reads_a_legacy_code_in_any_case_and_passes_the_rest() {
        assert_eq!(AssetCode::from_wire("XXDG").as_str(), "DOGE");
        assert_eq!(AssetCode::from_wire("xxbt").as_str(), "BTC");
        // Regression: the altname `XDG` read as itself, so Kraken's `XDGUSD`
        // never matched the `DOGE/USD` that `pairs` and the streams name.
        assert_eq!(AssetCode::from_wire("XDG").as_str(), "DOGE");
        assert_eq!(AssetCode::from_wire("ETH2.S").as_str(), "ETH2.S");
    }
}
