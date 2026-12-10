//! Decimal (de)serialization. Kraken sends money as decimal strings, a few
//! fields as JSON numbers; both decode exactly into [`Decimal`]. How a value is
//! published is the field's choice: [`number`] (a JSON number, digit for digit)
//! or [`string`] (a JSON string, digit for digit).

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serializer, de};
use std::{fmt, str::FromStr};

pub(crate) struct DecimalVisitor;

impl<'de> de::Visitor<'de> for DecimalVisitor {
    type Value = Decimal;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a decimal string or number")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Decimal, E> {
        Decimal::from_str(v).map_err(|e| E::custom(format!("{v:?} is not a decimal: {e}")))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Decimal, E> {
        Ok(v.into())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Decimal, E> {
        Ok(v.into())
    }

    /// Reached from a `serde_json::Value` number that is its own shortest float
    /// form, so its text is exact (`5000000.0` keeps its place).
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Decimal, E> {
        let number = serde_json::Number::from_f64(v)
            .ok_or_else(|| E::custom(format!("{v} is not a decimal")))?;
        from_number_text(number.as_str())
    }

    /// Any other JSON number arrives as its exact text (serde_json's
    /// `arbitrary_precision`), wrapped in a one-key map.
    fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Decimal, A::Error> {
        from_number_text(number_text(map)?.as_str())
    }
}

fn number_text<'de, A: de::MapAccess<'de>>(map: A) -> Result<serde_json::Number, A::Error> {
    serde_json::Number::deserialize(de::value::MapAccessDeserializer::new(map))
}

/// A venue's number. Float noise past a Decimal's 28 places (`1e-30`) rounds
/// to the 28th; an overflow is refused.
fn from_number_text<E: de::Error>(text: &str) -> Result<Decimal, E> {
    let parsed = match Decimal::from_str(text) {
        Err(rust_decimal::Error::ScaleExceedsMaximumPrecision(_)) => match spelled_out(text) {
            Some(plain) => Decimal::from_str(&plain).map(|rounded| rounded.normalize()),
            None => Decimal::from_str(text),
        },
        parsed => parsed,
    };
    parsed.map_err(|e| E::custom(format!("{text} is not a decimal: {e}")))
}

/// A negative exponent as plain digits (`1.5e-30` as `0.0…015`), which
/// `from_str` rounds to 28 places. `None` for any other form.
fn spelled_out(text: &str) -> Option<String> {
    let (mantissa, exponent) = text.split_once(['e', 'E'])?;
    let shift: usize = exponent.strip_prefix('-')?.parse().ok()?;
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(unsigned) => ("-", unsigned),
        None => ("", mantissa),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    // Beyond 29 leading zeros, rounding to 28 places is always zero.
    let zeros = shift.checked_sub(whole.len())?.min(29);
    Some(format!("{sign}0.{}{whole}{fraction}", "0".repeat(zeros)))
}

fn decode<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
    deserializer.deserialize_any(DecimalVisitor)
}

/// A number as Kraken sent it, digit for digit: a field of its own, or one
/// place in a positional wire array (`["81401.4", "1", "1.000"]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(transparent)]
pub struct Number(#[serde(with = "number")] pub Decimal);

struct OptionVisitor;

impl<'de> de::Visitor<'de> for OptionVisitor {
    type Value = Option<Decimal>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a decimal string, number or null")
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        decode(deserializer).map(Some)
    }
}

fn decode_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Decimal>, D::Error> {
    deserializer.deserialize_option(OptionVisitor)
}

/// Published as a JSON number.
pub(crate) mod number {
    use super::*;
    use serde::Serialize;

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        decode(d)
    }

    pub(crate) fn serialize<S: Serializer>(value: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        Serialize::serialize(value, s)
    }

    pub(crate) mod option {
        use super::*;

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Decimal>, D::Error> {
            decode_option(d)
        }

        pub(crate) fn serialize<S: Serializer>(
            value: &Option<Decimal>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            Serialize::serialize(value, s)
        }
    }
}

/// A decimal the caller wrote into a request's own JSON (a Futures batch
/// file): a number must fit exactly; a string also follows kraken-types'
/// amount grammar, so `"0_01"` is refused rather than read as 1.
/// Venue replies keep [`number`]'s lenient decode.
pub(crate) mod written {
    use super::*;

    struct WrittenVisitor;

    impl<'de> de::Visitor<'de> for WrittenVisitor {
        type Value = Decimal;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a decimal number or amount string")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Decimal, E> {
            kraken_types::amount::parse(v).map_err(E::custom)
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Decimal, E> {
            DecimalVisitor.visit_u64(v)
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Decimal, E> {
            DecimalVisitor.visit_i64(v)
        }

        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Decimal, E> {
            let number = serde_json::Number::from_f64(v)
                .ok_or_else(|| E::custom(format!("{v} is not a decimal")))?;
            exact_number(&number)
        }

        /// No rounding: an amount the caller wrote past 28 places is refused.
        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Decimal, A::Error> {
            let number = number_text(map)?;
            exact_number(&number)
        }
    }

    fn exact_number<E: de::Error>(number: &serde_json::Number) -> Result<Decimal, E> {
        kraken_types::amount::parse_number(number.as_str())
            .map_err(|e| E::custom(format!("{number} is not a decimal: {e}")))
    }

    pub(crate) use super::number::serialize;

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        d.deserialize_any(WrittenVisitor)
    }

    pub(crate) mod option {
        use super::*;

        struct OptionVisitor;

        impl<'de> de::Visitor<'de> for OptionVisitor {
            type Value = Option<Decimal>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a decimal number, amount string or null")
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                super::deserialize(d).map(Some)
            }
        }

        pub(crate) use crate::decimal::number::option::serialize;

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Decimal>, D::Error> {
            d.deserialize_option(OptionVisitor)
        }
    }
}

/// Published as the decimal string, digit for digit.
pub(crate) mod string {
    use super::*;

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        decode(d)
    }

    pub(crate) fn serialize<S: Serializer>(value: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(value)
    }

    pub(crate) mod option {
        use super::*;

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Decimal>, D::Error> {
            decode_option(d)
        }

        pub(crate) fn serialize<S: Serializer>(
            value: &Option<Decimal>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => s.collect_str(value),
                None => s.serialize_none(),
            }
        }
    }

    /// Kraken's Futures history writes an absent decimal as `""`; it decodes
    /// as `None` and publishes as `""` again.
    pub(crate) mod or_empty {
        use super::*;

        struct OrEmptyVisitor;

        impl<'de> de::Visitor<'de> for OrEmptyVisitor {
            type Value = Option<Decimal>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a decimal string, an empty string or a number")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v.is_empty() {
                    return Ok(None);
                }
                DecimalVisitor.visit_str(v).map(Some)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                DecimalVisitor.visit_u64(v).map(Some)
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                DecimalVisitor.visit_i64(v).map(Some)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                DecimalVisitor.visit_f64(v).map(Some)
            }

            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                DecimalVisitor.visit_map(map).map(Some)
            }
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Decimal>, D::Error> {
            d.deserialize_any(OrEmptyVisitor)
        }

        pub(crate) fn serialize<S: Serializer>(
            value: &Option<Decimal>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => s.collect_str(value),
                None => s.serialize_str(""),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Serialize, Deserialize)]
    struct Exact(#[serde(with = "string")] Decimal);

    #[test]
    fn a_float_on_the_wire_decodes_as_written() {
        let Exact(value) = serde_json::from_str("0.99").unwrap();
        assert_eq!(value.to_string(), "0.99");
    }

    #[test]
    fn a_non_decimal_string_names_the_value() {
        let err = serde_json::from_str::<Exact>(r#""1,5""#).unwrap_err();
        assert!(
            err.to_string().contains(r#""1,5" is not a decimal"#),
            "{err}"
        );
    }

    #[test]
    fn a_futures_integer_stays_an_integer() {
        let price: Number = serde_json::from_str("81346").unwrap();
        assert_eq!(serde_json::to_string(&price).unwrap(), "81346");
        let size: Number = serde_json::from_str("0.0001").unwrap();
        assert_eq!(serde_json::to_string(&size).unwrap(), "0.0001");
    }

    #[derive(Debug, Deserialize)]
    struct Written(#[serde(with = "written")] Decimal);

    /// Regression: a Futures batch file's `"size": "0_01"` went out as 1.
    #[test]
    fn a_written_amount_string_is_read_strictly() {
        assert!(serde_json::from_str::<Written>(r#""0_01""#).is_err());
        let Written(size) = serde_json::from_str(r#""0.01""#).unwrap();
        assert_eq!(size, Decimal::new(1, 2));
        let Written(size) = serde_json::from_str("1").unwrap();
        assert_eq!(size, Decimal::ONE);
    }

    /// Regression: a strict parse refused the 30 places this float prints as,
    /// so `futures accounts` failed to decode.
    #[test]
    fn a_tiny_futures_float_decodes() {
        let pnl: Number = serde_json::from_str("1.4210854715202004e-14").unwrap();
        assert!(
            pnl.0 > Decimal::ZERO && pnl.0 < Decimal::new(1, 13),
            "{}",
            pnl.0
        );
    }

    #[test]
    fn a_futures_float_past_28_places_rounds_to_zero() {
        let pnl: Number = serde_json::from_str("1e-30").unwrap();
        assert_eq!(pnl.0, Decimal::ZERO);
    }

    #[test]
    fn a_large_negative_exponent_rounds_to_zero_without_unbounded_padding() {
        for raw in ["1e-999999999", "-1E-999999999", "1e-4294967295"] {
            assert!(spelled_out(raw).unwrap().len() <= 33, "{raw}");
            let number: Number = serde_json::from_str(raw).unwrap();
            assert_eq!(number.0, Decimal::ZERO, "{raw}");
        }
        assert!(spelled_out("1e-18446744073709551615").unwrap().len() <= 33);
        assert!(serde_json::from_str::<Number>("1e-18446744073709551615").is_err());
    }

    #[test]
    fn a_futures_float_past_28_places_keeps_its_28th() {
        let pnl: Number = serde_json::from_str("123456e-30").unwrap();
        assert_eq!(pnl.0, Decimal::new(1235, 28));
    }

    #[test]
    fn a_number_too_large_for_a_decimal_is_refused() {
        assert!(serde_json::from_str::<Number>("1e30").is_err());
    }

    #[test]
    fn a_written_amount_past_28_places_is_refused_not_rounded() {
        for raw in [
            "1e-30",
            "2.9e-28",
            "0.000000000000000000000000000001",
            "0.12345678901234567890123456789",
            "0.12345678901234567890123456789e0",
        ] {
            assert!(serde_json::from_str::<Written>(raw).is_err(), "{raw}");
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert!(serde_json::from_value::<Written>(value).is_err(), "{raw}");
        }
    }

    #[test]
    fn a_written_exponent_amount_keeps_its_exact_value() {
        for raw in ["8e-6", "1e-28", "1.5E+2"] {
            let Written(direct) = serde_json::from_str(raw).unwrap();
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            let Written(buffered) = serde_json::from_value(value).unwrap();
            assert_eq!(buffered, direct, "{raw}");
            assert_eq!(direct, raw.parse::<Decimal>().unwrap(), "{raw}");
        }
    }

    #[test]
    fn a_futures_integral_float_stays_a_float() {
        for wire in ["5000000.0", "0.0", "-2.0"] {
            let volume: Number = serde_json::from_str(wire).unwrap();
            assert_eq!(serde_json::to_string(&volume).unwrap(), wire);
        }
    }

    proptest! {
        #[test]
        fn a_decimal_string_round_trips_digit_for_digit(mantissa in any::<i64>(), scale in 0u32..=18) {
            let wire = serde_json::to_string(&Decimal::new(mantissa, scale).to_string()).unwrap();
            let decoded: Exact = serde_json::from_str(&wire).unwrap();
            prop_assert_eq!(serde_json::to_string(&decoded).unwrap(), wire);
        }
    }
}
