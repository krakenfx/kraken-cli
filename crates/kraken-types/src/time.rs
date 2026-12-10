//! Lossless Unix time tokens and their optional UTC representation.

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// A Unix timestamp published as its wire token, `"1688667796.8802"`. Kraken
/// sends seconds as a number with a fractional part; the published string is
/// never an f64 re-encoding of a decimal the caller cannot see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UnixTime(String);

impl UnixTime {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// UTC ISO 8601 at the precision of the venue's decimal seconds. An unset
    /// zero, an invalid token or a date outside the four-digit year range
    /// has no representation; the original token is always available.
    #[must_use]
    pub fn iso8601(&self) -> Option<IsoTimestamp> {
        use chrono::Datelike as _;
        use rust_decimal::prelude::ToPrimitive as _;
        // Text also arrives from the venue. Validate its number grammar before
        // sharing the lossless parser used for numeric REST fields.
        let number: serde_json::Number = self.0.parse().ok()?;
        let seconds = crate::amount::parse_number(number.as_str()).ok()?;
        if seconds.is_zero() {
            return None;
        }
        let whole = seconds.floor();
        let date = chrono::DateTime::from_timestamp(whole.to_i64()?, 0)?;
        if !(0..=9999).contains(&date.year()) {
            return None;
        }
        let fraction = (seconds - whole).normalize().to_string();
        Some(IsoTimestamp(format!(
            "{}{}Z",
            date.format("%Y-%m-%dT%H:%M:%S"),
            fraction.strip_prefix('0')?
        )))
    }

    /// The instant, exact to the sent digits down to the nanosecond; `None`
    /// for a token that is not a time or is out of range.
    #[must_use]
    pub fn to_utc(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        use rust_decimal::prelude::ToPrimitive as _;
        let seconds: rust_decimal::Decimal = self.0.parse().ok()?;
        let nanos = (seconds.fract() * rust_decimal::Decimal::from(1_000_000_000)).to_u32()?;
        chrono::DateTime::from_timestamp(seconds.trunc().to_i64()?, nanos)
    }
}

impl From<u64> for UnixTime {
    fn from(seconds: u64) -> Self {
        Self(seconds.to_string())
    }
}

impl<'de> Deserialize<'de> for UnixTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Number(serde_json::Number),
            Text(String),
        }
        Ok(Self(match Wire::deserialize(d)? {
            Wire::Number(n) => n.to_string(),
            Wire::Text(s) => s,
        }))
    }
}

impl fmt::Display for UnixTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A UTC ISO 8601 date rendered from exact decimal Unix seconds. The fractional
/// part can contain more than nine digits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct IsoTimestamp(String);

impl IsoTimestamp {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IsoTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<IsoTimestamp> for String {
    fn from(value: IsoTimestamp) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fractional_timestamp_keeps_its_wire_digits() {
        let time: UnixTime = serde_json::from_str("1792499896.0352738").unwrap();
        assert_eq!(time.as_str(), "1792499896.0352738");
    }

    #[test]
    fn iso_time_preserves_signed_fractional_seconds_and_omits_sentinels() {
        for (token, expected) in [
            ("1", Some("1970-01-01T00:00:01Z")),
            ("1.0000000001", Some("1970-01-01T00:00:01.0000000001Z")),
            ("-0.25", Some("1969-12-31T23:59:59.75Z")),
            ("1.25e1", Some("1970-01-01T00:00:12.5Z")),
            ("1.123456789012345678901234567890123456e0", None),
            ("1.000000000000000000000000000000001e0", None),
            ("-1.123456789012345678901234567890123456e0", None),
            ("1_2", None),
            ("0.0000", None),
            ("253402300800", None),
            ("soon", None),
        ] {
            let timestamp = UnixTime(token.to_owned());
            assert_eq!(
                timestamp.iso8601().as_ref().map(IsoTimestamp::as_str),
                expected,
                "{token}"
            );
            assert_eq!(timestamp.as_str(), token);
        }
    }

    #[test]
    fn a_fractional_timestamp_reads_as_its_exact_instant() {
        let time: UnixTime = serde_json::from_str("1792499896.0352738").unwrap();
        let instant = time.to_utc().unwrap();
        assert_eq!(instant.timestamp(), 1_792_499_896);
        assert_eq!(instant.timestamp_subsec_nanos(), 35_273_800);
    }

    #[test]
    fn a_token_that_is_not_a_time_has_no_instant() {
        let time: UnixTime = serde_json::from_str(r#""soon""#).unwrap();
        assert!(time.to_utc().is_none());
    }
}
