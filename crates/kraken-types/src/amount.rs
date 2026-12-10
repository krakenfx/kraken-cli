//! The CLI's amount grammar; not in the SDK, whose callers hand it a
//! `Decimal` already.
//!
//! `Decimal::from_str` skips `_` (`0_01` reads as 1), takes an exponent and
//! rounds past 28 digits, so a typed amount could reach Kraken as a number
//! nobody wrote. [`parse`] reads `digits[.digits]` exactly or refuses.

use crate::error::AmountError;
use rust_decimal::Decimal;
use std::{fmt, str::FromStr};

/// Digits a `Decimal` holds for every magnitude; a longer amount may round.
const MAX_SIGNIFICANT_DIGITS: usize = 28;

/// The grammar as a JSON Schema `pattern`, for tool clients.
#[cfg(feature = "schema")]
pub(crate) const PATTERN: &str = r"^[0-9]+(\.[0-9]+)?$";

/// [`PATTERN`] with at least one digit that is not zero.
#[cfg(feature = "schema")]
const POSITIVE_PATTERN: &str = r"^([0-9]*[1-9][0-9]*(\.[0-9]+)?|[0-9]+\.[0-9]*[1-9][0-9]*)$";

/// An amount exactly as written: digits with an optional fractional part. No
/// sign, `_`, exponent, bare `.` or whitespace.
pub fn parse(raw: &str) -> Result<Decimal, AmountError> {
    if !is_plain_decimal(raw) {
        return Err(AmountError::Malformed(raw.to_owned()));
    }
    if significant_digits(raw) > MAX_SIGNIFICANT_DIGITS {
        return Err(AmountError::Unrepresentable(raw.to_owned()));
    }
    Decimal::from_str_exact(raw).map_err(|_| AmountError::Unrepresentable(raw.to_owned()))
}

/// Parse an already-validated JSON number, including exponent notation.
///
/// # Errors
/// Returns an error when the number cannot be represented exactly.
pub fn parse_number(raw: &str) -> Result<Decimal, rust_decimal::Error> {
    let (mantissa, exponent) = raw.split_once(['e', 'E']).unwrap_or((raw, "0"));
    if let Ok(value) = Decimal::from_str_exact(mantissa) {
        if mantissa == raw {
            return Ok(value);
        }
        if let Ok(value) = Decimal::from_scientific(raw) {
            return Ok(value);
        }
    }
    // A coefficient or scale that does not fit on its own can still name an
    // exact value after the exponent and trailing zeros cancel.
    let unsigned = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let digits = [whole, fraction].concat();
    let digits = digits.trim_start_matches('0');
    let coefficient = digits.trim_end_matches('0');
    if coefficient.is_empty() {
        return Ok(Decimal::ZERO);
    }
    let range = rust_decimal::Error::ExceedsMaximumPossibleValue;
    let power = exponent.parse::<i64>().map_err(|_| range.clone())?;
    let zeros = i64::try_from(digits.len() - coefficient.len()).map_err(|_| range.clone())?;
    let places = i64::try_from(fraction.len()).map_err(|_| range.clone())?;
    let power = power.saturating_add(zeros - places);
    Decimal::from_str_exact(coefficient)?;
    let sign = if mantissa.starts_with('-') { "-" } else { "" };
    Decimal::from_scientific(&format!("{sign}{coefficient}e{power}"))
}

fn is_plain_decimal(raw: &str) -> bool {
    let is_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    match raw.split_once('.') {
        Some((whole, fraction)) => is_digits(whole) && is_digits(fraction),
        None => is_digits(raw),
    }
}

fn significant_digits(raw: &str) -> usize {
    raw.bytes()
        .filter(u8::is_ascii_digit)
        .skip_while(|&b| b == b'0')
        .count()
}

/// A non-negative amount read through [`parse`], for the argument types clap,
/// serde and schemars hang the grammar on. Requests hold the `Decimal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Amount(Decimal);

impl FromStr for Amount {
    type Err = AmountError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        parse(raw).map(Self)
    }
}

/// A whole number of units is always in the grammar; argument defaults use it.
impl From<u32> for Amount {
    fn from(units: u32) -> Self {
        Self(Decimal::from(units))
    }
}

impl From<Amount> for Decimal {
    fn from(amount: Amount) -> Self {
        amount.0
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl serde::Serialize for Amount {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}

/// Strings only, as the published tool schema types an amount.
impl<'de> serde::Deserialize<'de> for Amount {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for Amount {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Amount".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "pattern": PATTERN })
    }
}

/// An [`Amount`] above zero: a volume or a price that prices an order. Zero
/// prices nothing, so the grammar refuses it before any read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct PositiveAmount(Amount);

impl FromStr for PositiveAmount {
    type Err = AmountError;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let amount: Amount = raw.parse()?;
        if amount.0.is_zero() {
            return Err(AmountError::Zero(raw.to_owned()));
        }
        Ok(Self(amount))
    }
}

impl From<PositiveAmount> for Decimal {
    fn from(amount: PositiveAmount) -> Self {
        amount.0.into()
    }
}

impl<'de> serde::Deserialize<'de> for PositiveAmount {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for PositiveAmount {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PositiveAmount".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "pattern": POSITIVE_PATTERN })
    }
}

/// A request's `Decimal` field read through the amount grammar.
pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
    <Amount as serde::Deserialize>::deserialize(d).map(Decimal::from)
}

pub(crate) fn deserialize_option<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Decimal>, D::Error> {
    <Option<Amount> as serde::Deserialize>::deserialize(d).map(|amount| amount.map(Decimal::from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn exact_json_numbers_keep_their_digits_and_scale() {
        for (raw, expected) in [
            ("0", "0"),
            ("1.2300", "1.2300"),
            ("8e-6", "0.000008"),
            ("1.5E+2", "150"),
            ("1.23e1", "12.3"),
            ("-1.5e-2", "-0.015"),
            ("1e-28", "0.0000000000000000000000000001"),
            ("1.0e-28", "0.0000000000000000000000000001"),
            ("0.00000000000000000000000000001e29", "1"),
            (
                "-792281625142643375935439503350e-1",
                "-79228162514264337593543950335",
            ),
            (
                "79228162514264337593543950335",
                "79228162514264337593543950335",
            ),
        ] {
            assert_eq!(parse_number(raw).unwrap().to_string(), expected, "{raw}");
        }
    }

    #[test]
    fn an_out_of_range_json_number_is_refused() {
        for raw in ["1e29", "1e-29", "2.9e-28", "1e4294967295", "1e-4294967295"] {
            assert!(parse_number(raw).is_err(), "{raw}");
        }
    }

    /// The flag and the MCP argument refuse it alike.
    #[test]
    fn a_positive_amount_refuses_zero_in_any_spelling() {
        for raw in ["0", "0.0", "000.000"] {
            assert_eq!(
                raw.parse::<PositiveAmount>(),
                Err(AmountError::Zero(raw.into())),
                "{raw}"
            );
            assert!(serde_json::from_str::<PositiveAmount>(&format!("{raw:?}")).is_err());
        }
    }

    /// Regression: `0_01` reached Kraken as volume 1.
    #[test]
    fn a_digit_separator_is_refused_not_skipped() {
        assert_eq!(parse("0_01"), Err(AmountError::Malformed("0_01".into())));
    }

    #[test]
    fn a_sign_is_refused() {
        for raw in ["+1", "-1"] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn an_exponent_is_refused() {
        assert!(parse("1e-2").is_err());
    }

    #[test]
    fn a_bare_point_is_refused_at_either_end() {
        for raw in [".5", "5.", "."] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }

    /// `bc` prints `.00166666`; the shipped skills add the leading zero with
    /// printf, and that form reads exactly.
    #[test]
    fn the_bc_form_needs_its_leading_zero() {
        assert_eq!(
            parse(".00166666"),
            Err(AmountError::Malformed(".00166666".into()))
        );
        assert_eq!(parse("0.00166666"), Ok(Decimal::new(166_666, 8)));
    }

    #[test]
    fn whitespace_and_emptiness_are_refused() {
        for raw in ["", " 1", "1 ", "1 000", "1,5"] {
            assert!(parse(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn an_amount_past_28_digits_is_refused_not_rounded() {
        assert_eq!(
            parse("0.12345678901234567890123456789"),
            Err(AmountError::Unrepresentable(
                "0.12345678901234567890123456789".into()
            ))
        );
        assert!(parse("12345678901234567890123456789").is_err());
    }

    #[test]
    fn leading_zeros_are_not_significant() {
        assert_eq!(
            parse("0.0000000000000000000000000001"),
            Ok(Decimal::new(1, 28))
        );
    }

    #[test]
    fn zero_is_an_amount() {
        assert_eq!(parse("0"), Ok(Decimal::ZERO));
    }

    /// The tool schema types an amount as a string, and serde holds it to that.
    #[test]
    fn a_json_number_is_refused() {
        assert!(serde_json::from_str::<Amount>("0.5").is_err());
        assert_eq!(
            Decimal::from(serde_json::from_str::<Amount>(r#""0.5""#).unwrap()),
            Decimal::new(5, 1)
        );
    }

    proptest! {
        #[test]
        fn an_amount_written_digits_dot_digits_reads_back_exactly(
            mantissa in 0..i64::MAX,
            scale in 0u32..=18,
        ) {
            let written = Decimal::new(mantissa, scale).to_string();
            let amount: Amount = written.parse().unwrap();
            prop_assert_eq!(amount.to_string(), written.clone());
            prop_assert_eq!(serde_json::to_string(&amount).unwrap(), format!("{written:?}"));
        }
    }
}
