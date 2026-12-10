//! Kraken Futures order types and contract symbols. A contract is not a
//! `BASE/QUOTE` pair, so
//! [`crate::Symbol`] refuses `PF_XBTUSD`.
//!
//! kraken-api-sdk's futures release keeps the symbol a `String` and checks it
//! with [`is_futures_wire_symbol`] in `validate()`. [`Symbol`] holds only what
//! that check accepts, so a symbol passes to the SDK as `String::from(symbol)`.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// The execution types Kraken can report on its open Futures orders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RestingOrderType {
    Limit,
    Stop,
    TakeProfit,
    TrailingStop,
}

/// Which price a trigger watches. serde and `Display` spell the CLI token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TriggerSignal {
    Mark,
    Index,
    Last,
}

impl TriggerSignal {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mark => "mark",
            Self::Index => "index",
            Self::Last => "last",
        }
    }
}

/// How a trailing stop's maximum deviation is measured; percent when unset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviationUnit {
    #[default]
    Percent,
    QuoteCurrency,
}

impl DeviationUnit {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::QuoteCurrency => "quote_currency",
        }
    }
}

/// A trailing stop's maximum deviation that live Kraken accepts: positive, and
/// within [`Self::PERCENT_MIN`]..=[`Self::PERCENT_MAX`] in percent.
/// <https://docs.kraken.com/api/docs/futures-api/trading/send-order>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrailingDeviation {
    amount: Decimal,
    unit: DeviationUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DeviationError {
    #[error("trailing-stop maximum deviation must be positive, got {0}")]
    NotPositive(Decimal),
    #[error(
        "a percent trailing-stop deviation must be from {min} to {max}, as Kraken accepts; \
         got {0}",
        min = TrailingDeviation::PERCENT_MIN,
        max = TrailingDeviation::PERCENT_MAX
    )]
    PercentOutOfRange(Decimal),
}

impl TrailingDeviation {
    pub const PERCENT_MIN: Decimal = Decimal::from_parts(1, 0, 0, false, 1);
    pub const PERCENT_MAX: Decimal = Decimal::from_parts(50, 0, 0, false, 0);

    pub fn new(amount: Decimal, unit: DeviationUnit) -> Result<Self, DeviationError> {
        if amount <= Decimal::ZERO {
            return Err(DeviationError::NotPositive(amount));
        }
        // Quote-currency deviations have no venue range.
        if unit == DeviationUnit::Percent
            && !(Self::PERCENT_MIN..=Self::PERCENT_MAX).contains(&amount)
        {
            return Err(DeviationError::PercentOutOfRange(amount));
        }
        Ok(Self { amount, unit })
    }

    pub const fn amount(self) -> Decimal {
        self.amount
    }

    pub const fn unit(self) -> DeviationUnit {
        self.unit
    }
}

/// A futures contract in the venue's wire form: `PF_XBTUSD` and `PI_XBTUSD`
/// (perpetual), `FI_XBTUSD_260327` and `FF_SOLUSD_260327` (fixed-date).
/// Its character set is closed, so it is always a safe URL path segment.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Symbol(String);

/// A perpetual contract: the only kind a futures paper account trades.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Perpetual(Symbol);

/// Each variant names the input as it was given.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SymbolError {
    #[error("'{0}' is not a futures symbol; use one like PF_XBTUSD")]
    Malformed(String),
    #[error("fixed-date contract '{0}' is not a perpetual; use one like PF_XBTUSD")]
    FixedDate(String),
}

// The two functions below are kraken-api-sdk's `types::stream_symbol` checks
// (futures release), kept line for line so the CLI accepts what the SDK does.
// Swap them for the SDK's once it ships futures.

/// The `PI` / `PF` / `FI` / `FF` product prefix of a Futures wire symbol, if it
/// has one.
pub fn futures_product(symbol: &str) -> Option<&str> {
    symbol
        .split_once('_')
        .map(|(product, _)| product)
        .filter(|product| matches!(*product, "PI" | "PF" | "FI" | "FF"))
}

pub fn is_futures_wire_symbol(symbol: &str) -> bool {
    let Some(product) = futures_product(symbol) else {
        return false;
    };
    let rest = &symbol[product.len() + 1..];
    if rest.is_empty() {
        return false;
    }
    let mut components = rest.split('_');
    let Some(instrument) = components.next() else {
        return false;
    };
    if instrument.is_empty()
        || !instrument
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return false;
    }
    match product {
        "PI" | "PF" => components.next().is_none(),
        "FI" | "FF" => {
            let Some(expiry) = components.next() else {
                return false;
            };
            components.next().is_none()
                && expiry.len() == 6
                && expiry.bytes().all(|b| b.is_ascii_digit())
        }
        _ => false,
    }
}

impl Symbol {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_perpetual(&self) -> bool {
        matches!(futures_product(&self.0), Some("PI" | "PF"))
    }

    /// Case-insensitive, for loose `--symbol` filters.
    pub fn matches(&self, filter: &str) -> bool {
        self.0.eq_ignore_ascii_case(filter)
    }
}

impl FromStr for Symbol {
    type Err = SymbolError;

    /// Typed input may be lowercase; the symbol it becomes never is.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let wire = raw.to_ascii_uppercase();
        if is_futures_wire_symbol(&wire) {
            Ok(Self(wire))
        } else {
            Err(SymbolError::Malformed(raw.to_owned()))
        }
    }
}

impl Perpetual {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn matches(&self, filter: &str) -> bool {
        self.0.matches(filter)
    }
}

impl TryFrom<Symbol> for Perpetual {
    type Error = SymbolError;

    fn try_from(symbol: Symbol) -> Result<Self, Self::Error> {
        if symbol.is_perpetual() {
            Ok(Self(symbol))
        } else {
            Err(SymbolError::FixedDate(symbol.0))
        }
    }
}

impl FromStr for Perpetual {
    type Err = SymbolError;

    /// Refusals name the input as typed, not its uppercase form.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::try_from(raw.parse::<Symbol>()?).map_err(|_| SymbolError::FixedDate(raw.to_owned()))
    }
}

impl TryFrom<String> for Symbol {
    type Error = SymbolError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        raw.parse()
    }
}

impl TryFrom<String> for Perpetual {
    type Error = SymbolError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        raw.parse()
    }
}

impl From<Symbol> for String {
    fn from(symbol: Symbol) -> Self {
        symbol.0
    }
}

impl From<Perpetual> for Symbol {
    fn from(perpetual: Perpetual) -> Self {
        perpetual.0
    }
}

impl From<Perpetual> for String {
    fn from(perpetual: Perpetual) -> Self {
        perpetual.0.0
    }
}

impl fmt::Display for TriggerSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for DeviationUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Perpetual {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn percent(amount: &str) -> Result<TrailingDeviation, DeviationError> {
        TrailingDeviation::new(amount.parse().unwrap(), DeviationUnit::Percent)
    }

    #[test]
    fn a_percent_deviation_takes_both_boundaries_and_nothing_past_them() {
        assert!(percent("0.1").is_ok());
        assert!(percent("50").is_ok());
        for outside in ["0.09", "50.01"] {
            assert_eq!(
                percent(outside),
                Err(DeviationError::PercentOutOfRange(outside.parse().unwrap()))
            );
        }
    }

    #[test]
    fn the_percent_range_error_names_the_range() {
        let err = percent("60").unwrap_err().to_string();
        assert!(err.contains("from 0.1 to 50"), "{err}");
    }

    #[test]
    fn a_quote_currency_deviation_has_no_range() {
        for amount in ["0.01", "80000"] {
            let amount = amount.parse().unwrap();
            assert!(TrailingDeviation::new(amount, DeviationUnit::QuoteCurrency).is_ok());
        }
    }

    #[test]
    fn a_zero_deviation_is_refused_in_either_unit() {
        for unit in [DeviationUnit::Percent, DeviationUnit::QuoteCurrency] {
            assert_eq!(
                TrailingDeviation::new(Decimal::ZERO, unit),
                Err(DeviationError::NotPositive(Decimal::ZERO))
            );
        }
    }

    /// A state file stores the serde token and the CLI prints `Display`; one
    /// spelling serves both.
    #[test]
    fn trigger_and_unit_tokens_are_their_serde_names() {
        let token = |value: serde_json::Value| value.as_str().map(str::to_owned);
        for signal in [
            TriggerSignal::Mark,
            TriggerSignal::Index,
            TriggerSignal::Last,
        ] {
            let json = serde_json::to_value(signal).unwrap();
            assert_eq!(token(json.clone()).as_deref(), Some(signal.as_str()));
            assert_eq!(
                serde_json::from_value::<TriggerSignal>(json).unwrap(),
                signal
            );
        }
        for unit in [DeviationUnit::Percent, DeviationUnit::QuoteCurrency] {
            let json = serde_json::to_value(unit).unwrap();
            assert_eq!(token(json.clone()).as_deref(), Some(unit.as_str()));
            assert_eq!(serde_json::from_value::<DeviationUnit>(json).unwrap(), unit);
        }
    }

    /// The SDK's own accept/refuse table, so the two cannot drift.
    #[test]
    fn accepts_only_native_futures_wire_shapes() {
        for symbol in [
            "PI_XBTUSD",
            "PF_ETHUSD",
            "FI_XBTUSD_251226",
            "FF_SOLUSD_251226",
        ] {
            assert!(is_futures_wire_symbol(symbol), "{symbol}");
        }
        for symbol in [
            "",
            "BTC/USD",
            "OF_XBTUSD",
            "pi_xbtusd",
            "PI_XBT/USD",
            "FI_XBTUSD_2512",
        ] {
            assert!(!is_futures_wire_symbol(symbol), "{symbol}");
        }
    }

    #[test]
    fn lowercase_input_becomes_the_uppercase_wire_form() {
        assert_eq!("pf_xbtusd".parse::<Symbol>().unwrap().as_str(), "PF_XBTUSD");
        assert_eq!(
            "PI_XBT/USD".parse::<Symbol>(),
            Err(SymbolError::Malformed("PI_XBT/USD".into()))
        );
    }

    #[test]
    fn a_fixed_date_contract_is_a_symbol_but_not_a_perpetual() {
        for raw in ["fi_xbtusd_260327", "FF_SOLUSD_251226"] {
            assert!(raw.parse::<Symbol>().is_ok(), "{raw}");
            assert_eq!(
                raw.parse::<Perpetual>(),
                Err(SymbolError::FixedDate(raw.into()))
            );
        }
        assert_eq!(
            "PI_XBTUSD".parse::<Perpetual>().unwrap().as_str(),
            "PI_XBTUSD"
        );
    }

    #[test]
    fn a_stored_perpetual_is_checked_on_load() {
        assert!(serde_json::from_str::<Perpetual>(r#""FI_XBTUSD_260327""#).is_err());
        assert_eq!(
            serde_json::from_str::<Perpetual>(r#""PF_XBTUSD""#).unwrap(),
            "PF_XBTUSD".parse().unwrap()
        );
    }
}
