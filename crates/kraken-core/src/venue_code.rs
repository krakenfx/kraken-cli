//! The Kraken error codes a failure's category turns on, read once from the
//! text a venue sends: a REST `error` entry, a WS `error` field, or a Futures
//! `error` string.

use crate::Rejection;

/// What a Kraken error text names. A Spot code matches as a prefix, so a text
/// joining several reads as its first; a Futures code must be the whole text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenueCode {
    /// `EAPI:Rate limit…`: the Spot REST call counter.
    RestRateLimit,
    /// `EService:Throttled…`: too many requests in flight at once.
    Throttled,
    /// `EOrder:Rate limit…`: the matching engine's per-pair limiter.
    TradingRateLimit,
    /// Futures `apiLimitExceeded`: its cost budget.
    FuturesRateLimit,
    /// The key was refused or lacks the permission asked for.
    AuthRejected,
    /// `EOrder:Unknown order…`: the engine holds no such order open.
    UnknownOrder,
    /// The order's volume or cost is under the pair's minimum.
    OrderBelowMinimum,
    /// `EOrder:Insufficient margin`: Kraken's margin pool has no funds, which
    /// is a platform limit, not the account's.
    MarginPoolUnavailable,
    /// The account's own margin does not cover the order.
    InsufficientMargin,
    /// The selected margin market restricts non-ECP accounts to reducing
    /// positions.
    NonEcp,
    /// Any other code.
    Other,
}

impl VenueCode {
    /// The fixable rejection this code names, if any.
    #[must_use]
    pub fn rejection(self) -> Option<Rejection> {
        match self {
            Self::OrderBelowMinimum => Some(Rejection::OrderBelowMinimum {
                pair: None,
                limits: None,
            }),
            Self::MarginPoolUnavailable => Some(Rejection::MarginPoolUnavailable),
            Self::InsufficientMargin => Some(Rejection::InsufficientMargin { shortfall: None }),
            Self::NonEcp => Some(Rejection::NonEcp),
            Self::RestRateLimit
            | Self::Throttled
            | Self::TradingRateLimit
            | Self::FuturesRateLimit
            | Self::AuthRejected
            | Self::UnknownOrder
            | Self::Other => None,
        }
    }
}

impl From<&str> for VenueCode {
    fn from(text: &str) -> Self {
        if text.starts_with("EAPI:Rate limit") {
            Self::RestRateLimit
        } else if text.starts_with("EService:Throttled") || text.starts_with("EService: Throttled")
        {
            Self::Throttled
        } else if text.starts_with("EOrder:Rate limit") {
            Self::TradingRateLimit
        } else if text == "apiLimitExceeded" {
            Self::FuturesRateLimit
        } else if text.starts_with("EGeneral:Permission")
            || text.starts_with("EAPI:Invalid key")
            || text == "authenticationError"
            || text == "insufficientPrivileges"
        {
            Self::AuthRejected
        } else if text.starts_with("EOrder:Unknown order") {
            Self::UnknownOrder
        } else if text.starts_with("EOrder:Order minimum not met")
            || text.starts_with("EOrder:Cost minimum not met")
            // Kraken also sends this undocumented code for volume below `ordermin`.
            || text.starts_with("EGeneral:Invalid arguments:volume minimum not met")
        {
            Self::OrderBelowMinimum
        } else if text.starts_with("EOrder:Insufficient initial margin")
            || text.starts_with("EOrder:Margin level too low")
        {
            Self::InsufficientMargin
        } else if text.starts_with("EOrder:Insufficient margin") {
            Self::MarginPoolUnavailable
        } else if text
            .strip_prefix("EOrder:Reduce only:Non-ECP")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', ',', ' ']))
        {
            Self::NonEcp
        } else {
            Self::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_throttle_reads_with_or_without_the_space_kraken_sometimes_sends() {
        assert_eq!(VenueCode::from("EService:Throttled"), VenueCode::Throttled);
        assert_eq!(
            VenueCode::from("EService: Throttled: 1741500000"),
            VenueCode::Throttled
        );
    }

    /// The Futures codes are whole words: a longer text naming one is not it.
    #[test]
    fn a_futures_code_matches_only_whole() {
        assert_eq!(
            VenueCode::from("insufficientPrivileges"),
            VenueCode::AuthRejected
        );
        assert_eq!(
            VenueCode::from("authenticationError, nonceBelowThreshold"),
            VenueCode::Other
        );
        assert_eq!(VenueCode::from("apiLimitExceeded!"), VenueCode::Other);
    }

    /// Joined codes read by the first, as a sign-in's code list arrives.
    #[test]
    fn joined_codes_read_by_the_first() {
        assert_eq!(
            VenueCode::from("EAPI:Invalid key, EGeneral:Internal error"),
            VenueCode::AuthRejected
        );
        assert_eq!(
            VenueCode::from("EGeneral:Internal error, EAPI:Invalid key"),
            VenueCode::Other
        );
    }

    #[test]
    fn each_minimum_rejection_reads_as_below_minimum() {
        for text in [
            "EOrder:Order minimum not met",
            "EOrder:Cost minimum not met",
            "EGeneral:Invalid arguments:volume minimum not met",
        ] {
            assert_eq!(
                VenueCode::from(text),
                VenueCode::OrderBelowMinimum,
                "{text}"
            );
        }
    }

    #[test]
    fn another_invalid_argument_is_not_a_minimum() {
        assert_eq!(
            VenueCode::from("EGeneral:Invalid arguments:volume"),
            VenueCode::Other
        );
    }

    /// Kraken's docs: the pool error names no account; the other two do.
    #[test]
    fn the_margin_pool_reads_apart_from_the_accounts_margin() {
        assert_eq!(
            VenueCode::from("EOrder:Insufficient margin"),
            VenueCode::MarginPoolUnavailable
        );
        for text in [
            "EOrder:Insufficient initial margin",
            "EOrder:Margin level too low",
        ] {
            assert_eq!(
                VenueCode::from(text),
                VenueCode::InsufficientMargin,
                "{text}"
            );
        }
    }

    #[test]
    fn an_unknown_order_is_only_the_order_engines() {
        assert_eq!(
            VenueCode::from("EOrder:Unknown order"),
            VenueCode::UnknownOrder
        );
        assert_eq!(VenueCode::from("EGeneral:Unknown order"), VenueCode::Other);
    }

    #[test]
    fn non_ecp_matches_a_complete_leading_reason() {
        for text in [
            "EOrder:Reduce only:Non-ECP",
            "EOrder:Reduce only:Non-ECP:detail",
            "EOrder:Reduce only:Non-ECP (market restriction)",
            "EOrder:Reduce only:Non-ECP, EOrder:Invalid price",
        ] {
            assert_eq!(VenueCode::from(text), VenueCode::NonEcp, "{text}");
        }
        for text in [
            "EOrder:Reduce only",
            "EOrder:Reduce only:Non-ECPX",
            "EOrder:Invalid price, EOrder:Reduce only:Non-ECP",
        ] {
            assert_eq!(VenueCode::from(text), VenueCode::Other, "{text}");
        }
    }
}
