//! Recovery for a whole Spot error reply, shared by REST and WebSocket callers.

use crate::{MAY_HAVE_EXECUTED, VenueCode};
use std::fmt;

/// Whether this request can change account state. Validation-only orders are
/// reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestEffect {
    ReadOnly,
    MayWrite,
}

impl RequestEffect {
    pub(crate) const fn from_writes(writes: bool) -> Self {
        if writes {
            Self::MayWrite
        } else {
            Self::ReadOnly
        }
    }
}

/// The venue's rejection and the recovery decision for this specific request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotRejection {
    /// The leading code describes the refusal the caller must handle.
    Reported(String),
    /// Every cause was temporary and the request only read or validated.
    RetryableRead(String),
    /// At least one cause leaves the submitted write's outcome unknown.
    Unconfirmed(String),
}

impl SpotRejection {
    /// Classify the entire error array. An empty array carries no venue
    /// rejection.
    #[must_use]
    pub fn from_codes(codes: Vec<String>, effect: RequestEffect) -> Option<Self> {
        let mut codes = split_joined_codes(codes);
        let mut auth = None;
        let mut non_ecp = None;
        let mut permanent = None;
        let mut generic = None;
        let mut rate_limit = None;
        let mut margin_pool = None;
        let mut unconfirmed = false;
        for (index, text) in codes.iter().enumerate() {
            let first = match Code::from(text.as_str()) {
                Code::Auth => &mut auth,
                Code::NonEcp => &mut non_ecp,
                Code::Permanent => &mut permanent,
                Code::Generic => &mut generic,
                Code::RateLimit => &mut rate_limit,
                Code::MarginPool => &mut margin_pool,
                Code::Ambiguous => {
                    unconfirmed |= effect == RequestEffect::MayWrite;
                    continue;
                }
                Code::Busy => continue,
            };
            first.get_or_insert(index);
        }
        // An uncertain write can keep its auth or throttle category, but a
        // code-specific remedy assumes the write was refused.
        let lead = if unconfirmed {
            auth.or(rate_limit)
        } else {
            // An order correction cannot lift an account eligibility restriction.
            auth.or(non_ecp)
                .or(permanent)
                .or(generic)
                .or(rate_limit)
                .or(margin_pool)
        };
        if let Some(index) = lead {
            codes[..=index].rotate_right(1);
        }
        let message = match codes.len() {
            0 => return None,
            1 => codes.pop()?,
            _ => codes.join(", "),
        };
        Some(if unconfirmed {
            Self::Unconfirmed(message)
        } else if effect == RequestEffect::ReadOnly && lead.is_none() {
            Self::RetryableRead(message)
        } else {
            Self::Reported(message)
        })
    }

    /// Every venue reason, with the actionable code first.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Reported(message) | Self::RetryableRead(message) | Self::Unconfirmed(message) => {
                message
            }
        }
    }
}

impl fmt::Display for SpotRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

// Some replies pack multiple codes into a single entry. A comma in a price
// or explanatory detail still belongs to the venue's original message.
fn split_joined_codes(codes: Vec<String>) -> Vec<String> {
    if !codes
        .iter()
        .any(|text| text.contains(',') || text.trim().len() != text.len())
    {
        return codes;
    }
    let mut separated = Vec::with_capacity(codes.len());
    for text in codes {
        let mut start = 0;
        for (comma, _) in text.match_indices(',') {
            let next = text[comma + 1..].trim_start();
            if next
                .strip_prefix('E')
                .and_then(|s| s.split_once(':'))
                .is_some_and(|(category, _)| {
                    category.starts_with(|c: char| c.is_ascii_uppercase())
                        && category.bytes().all(|c| c.is_ascii_alphabetic())
                })
            {
                separated.push(text[start..comma].trim().to_owned());
                start = text.len() - next.len();
            }
        }
        separated.push(text[start..].trim().to_owned());
    }
    separated
}

enum Code {
    Ambiguous,
    Busy,
    RateLimit,
    MarginPool,
    Auth,
    NonEcp,
    Permanent,
    Generic,
}

impl From<&str> for Code {
    fn from(text: &str) -> Self {
        // Any comma left after splitting codes introduces detail for the same reason.
        match text
            .split_once(',')
            .map_or(text, |(code, _)| code.trim_end())
        {
            "EService:Busy" | "EService:Unavailable" => Self::Busy,
            text if text.starts_with(MAY_HAVE_EXECUTED)
                || text == "EGeneral:Internal error"
                || text.starts_with("EGeneral:Internal error:") =>
            {
                Self::Ambiguous
            }
            text => match VenueCode::from(text) {
                VenueCode::RestRateLimit | VenueCode::TradingRateLimit | VenueCode::Throttled => {
                    Self::RateLimit
                }
                VenueCode::AuthRejected => Self::Auth,
                VenueCode::NonEcp => Self::NonEcp,
                VenueCode::MarginPoolUnavailable => Self::MarginPool,
                VenueCode::Other => Self::Generic,
                _ => Self::Permanent,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_around_a_code_preserves_an_uncertain_write() {
        let rate = "EAPI:Rate limit exceeded";
        let ambiguous = "EGeneral:Internal error";
        for codes in [
            vec![rate.to_owned(), format!(" {ambiguous} ")],
            vec![format!("{ambiguous} , {rate}")],
        ] {
            assert!(matches!(
                SpotRejection::from_codes(codes, RequestEffect::MayWrite),
                Some(SpotRejection::Unconfirmed(_))
            ));
        }
    }

    #[test]
    fn only_a_comma_before_a_venue_code_separates_reasons() {
        let detail = "EGeneral:Internal error, Example: see line 1,200";
        let compound = format!("{detail}, EAPI:Invalid key");
        let read = SpotRejection::from_codes(vec![compound], RequestEffect::ReadOnly);
        assert_eq!(
            read,
            Some(SpotRejection::Reported(format!(
                "EAPI:Invalid key, {detail}"
            )))
        );

        let read = SpotRejection::from_codes(vec![detail.to_owned()], RequestEffect::ReadOnly);
        assert_eq!(read, Some(SpotRejection::RetryableRead(detail.to_owned())));
    }
}
