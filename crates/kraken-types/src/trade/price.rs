//! The SDK's `Price`, plus the CLI grammar it is typed in.

use super::error::PriceError;
use crate::amount;
use rust_decimal::Decimal;
use std::str::FromStr;

const PERCENT: char = '%';

/// The grammar as a JSON Schema `pattern`, for tool clients.
#[cfg(feature = "schema")]
const PATTERN: &str = r"^([0-9]+(\.[0-9]+)?|[+-][0-9]+(\.[0-9]+)?%?)$";

/// A price-field value: absolute, or a relative offset from the reference
/// price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Price {
    /// REST: plain number (`"30000"`); WS: `price_type = "static"`.
    Absolute(Decimal),
    /// REST: `"+150"` / `"-150"` (quote) or `"+1.0%"` / `"-2.0%"` (percent);
    /// WS: the signed numeric + `price_type = "quote"` | `"pct"`.
    Offset {
        unit: PriceUnit,
        /// Signed; the sign gives the direction from the reference price.
        value: Decimal,
    },
}

/// Unit for a relative [`Price::Offset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceUnit {
    /// Notional offset in the quote currency. REST: no suffix; WS `price_type
    /// "quote"`.
    Quote,
    /// Percentage offset. REST: `%` suffix; WS `price_type "pct"`.
    Percent,
}

impl From<Decimal> for Price {
    fn from(d: Decimal) -> Self {
        Price::Absolute(d)
    }
}

impl Price {
    /// Not in the SDK: the figure a ledger can book. An offset is the venue's
    /// to resolve against a last trade no ledger sees.
    #[must_use]
    pub fn absolute(self) -> Option<Decimal> {
        match self {
            Price::Absolute(price) => Some(price),
            Price::Offset { .. } => None,
        }
    }

    /// REST form-encoded value. Kraken requires the explicit `+` on a relative
    /// price. `pub`, not the SDK's `pub(crate)`: the encoders live in other
    /// crates.
    #[must_use]
    pub fn to_rest_form(self) -> String {
        match self {
            Price::Absolute(d) => d.to_string(),
            Price::Offset { unit, value } => {
                let signed = if value.is_sign_negative() {
                    value.to_string()
                } else {
                    format!("+{value}")
                };
                match unit {
                    PriceUnit::Quote => signed,
                    PriceUnit::Percent => format!("{signed}{PERCENT}"),
                }
            }
        }
    }

    /// WS `(numeric value, price_type)`. Direction rides the numeric sign.
    #[must_use]
    pub fn to_ws(self) -> (Decimal, &'static str) {
        match self {
            Price::Absolute(d) => (d, "static"),
            Price::Offset {
                unit: PriceUnit::Quote,
                value,
            } => (value, "quote"),
            Price::Offset {
                unit: PriceUnit::Percent,
                value,
            } => (value, "pct"),
        }
    }
}

/// Not in the SDK: `50000` is absolute, `+10`/`-10` a quote offset,
/// `+1.5%`/`-2%` a percent offset. `#`, a zero offset and an unsigned `%` are
/// refused.
impl FromStr for Price {
    type Err = PriceError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.starts_with('#') {
            return Err(PriceError::EitherDirection(raw.to_owned()));
        }
        let (negative, unsigned) = match raw.strip_prefix(['+', '-']) {
            Some(rest) => (Some(raw.starts_with('-')), rest),
            None => (None, raw),
        };
        let (unit, number) = match unsigned.strip_suffix(PERCENT) {
            Some(number) => (PriceUnit::Percent, number),
            None => (PriceUnit::Quote, unsigned),
        };
        let magnitude = amount::parse(number)?;
        match negative {
            None if unit == PriceUnit::Percent => Err(PriceError::UnsignedPercent(raw.to_owned())),
            None => Ok(Price::Absolute(magnitude)),
            Some(_) if magnitude.is_zero() => Err(PriceError::ZeroOffset(raw.to_owned())),
            Some(negative) => Ok(Price::Offset {
                unit,
                value: if negative { -magnitude } else { magnitude },
            }),
        }
    }
}

/// Not in the SDK: the REST string form, for batch files and tool arguments.
impl serde::Serialize for Price {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_rest_form())
    }
}

impl<'de> serde::Deserialize<'de> for Price {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for Price {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Price".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "pattern": PATTERN })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AmountError;
    use proptest::prelude::*;

    fn dec(raw: &str) -> Decimal {
        raw.parse().unwrap()
    }

    fn offset(unit: PriceUnit, value: &str) -> Price {
        Price::Offset {
            unit,
            value: dec(value),
        }
    }

    /// The SDK's own cases (`price_to_rest_form_*`, `price_to_ws_*`), so the
    /// wire strings cannot drift from the SDK's.
    #[test]
    fn the_wire_forms_are_the_sdks() {
        assert_eq!(Price::Absolute(dec("30000")).to_rest_form(), "30000");
        assert_eq!(offset(PriceUnit::Quote, "150").to_rest_form(), "+150");
        assert_eq!(offset(PriceUnit::Quote, "-150").to_rest_form(), "-150");
        assert_eq!(offset(PriceUnit::Percent, "1.0").to_rest_form(), "+1.0%");
        assert_eq!(offset(PriceUnit::Percent, "1.5").to_rest_form(), "+1.5%");
        assert_eq!(offset(PriceUnit::Percent, "-2.0").to_rest_form(), "-2.0%");

        assert_eq!(
            Price::Absolute(dec("30000")).to_ws(),
            (dec("30000"), "static")
        );
        assert_eq!(
            offset(PriceUnit::Quote, "150").to_ws(),
            (dec("150"), "quote")
        );
        assert_eq!(
            offset(PriceUnit::Percent, "-2.0").to_ws(),
            (dec("-2.0"), "pct")
        );
    }

    #[test]
    fn each_form_of_the_grammar_reads_as_its_variant() {
        assert_eq!("50000".parse(), Ok(Price::Absolute(dec("50000"))));
        assert_eq!("+10".parse(), Ok(offset(PriceUnit::Quote, "10")));
        assert_eq!("-10".parse(), Ok(offset(PriceUnit::Quote, "-10")));
        assert_eq!("+1.5%".parse(), Ok(offset(PriceUnit::Percent, "1.5")));
        assert_eq!("-2%".parse(), Ok(offset(PriceUnit::Percent, "-2")));
    }

    #[test]
    fn a_hash_offset_is_refused() {
        assert_eq!(
            "#5".parse::<Price>(),
            Err(PriceError::EitherDirection("#5".into()))
        );
    }

    #[test]
    fn a_zero_offset_is_refused() {
        for raw in ["+0", "-0.00", "+0%"] {
            assert_eq!(
                raw.parse::<Price>(),
                Err(PriceError::ZeroOffset(raw.into()))
            );
        }
    }

    #[test]
    fn a_percentage_without_a_sign_is_refused() {
        assert_eq!(
            "2%".parse::<Price>(),
            Err(PriceError::UnsignedPercent("2%".into()))
        );
    }

    /// Regression: `0_01` reached Kraken as 1.
    #[test]
    fn the_number_goes_through_the_amount_grammar() {
        assert_eq!(
            "+0_01".parse::<Price>(),
            Err(PriceError::Amount(AmountError::Malformed("0_01".into())))
        );
        for raw in ["", "+", "1e5", "50,000", "5%%", "++5", "+-5", ".5"] {
            assert!(raw.parse::<Price>().is_err(), "{raw:?}");
        }
    }

    fn any_price() -> impl Strategy<Value = Price> {
        let magnitude = (1..i64::MAX, 0u32..=18).prop_map(|(m, s)| Decimal::new(m, s));
        prop_oneof![
            (0..i64::MAX, 0u32..=18).prop_map(|(m, s)| Price::Absolute(Decimal::new(m, s))),
            (magnitude, any::<bool>(), any::<bool>()).prop_map(|(magnitude, negative, percent)| {
                Price::Offset {
                    unit: if percent {
                        PriceUnit::Percent
                    } else {
                        PriceUnit::Quote
                    },
                    value: if negative { -magnitude } else { magnitude },
                }
            }),
        ]
    }

    proptest! {
        #[test]
        fn a_price_round_trips_through_its_rest_form(price in any_price()) {
            prop_assert_eq!(price.to_rest_form().parse::<Price>(), Ok(price));
            let json = serde_json::to_string(&price).unwrap();
            prop_assert_eq!(serde_json::from_str::<Price>(&json).unwrap(), price);
        }
    }
}
