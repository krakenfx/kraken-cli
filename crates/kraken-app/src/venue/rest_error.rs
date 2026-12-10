//! The REST backend's failures in the published error taxonomy. Only the venue
//! sees a `RestError`: its methods return [`crate::errors::Result`].

use crate::errors::KrakenError;
use kraken_core::SpotRejection;
use kraken_rest::RestError;

/// Render the REST client's recovery decision in the published envelope.
impl From<RestError> for KrakenError {
    fn from(err: RestError) -> Self {
        match err {
            RestError::Transport(e) => e.into(),
            RestError::Rejected(code) => Self::from_kraken_error(&code),
            RestError::RetryableRejection(message) => Self::RetryableRead(message),
            e @ RestError::Status { .. } => Self::Network(e.to_string()),
            e @ (RestError::Decode { .. } | RestError::NotText { .. }) => {
                Self::Parse(e.to_string())
            }
            RestError::Unconfirmed(cause) => match *cause {
                RestError::Rejected(message) => SpotRejection::Unconfirmed(message).into(),
                other => Self::Unconfirmed(Box::new(other.into())),
            },
            RestError::Encode(reason) => Self::Validation(reason),
            RestError::Signing(reason) => Self::Auth(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_core::ErrorCategory;

    #[test]
    fn only_a_temporary_read_gets_backoff_guidance() {
        let code = "EGeneral:Internal error:5";
        let read = KrakenError::from(RestError::RetryableRejection(code.into())).to_json_envelope();
        assert_eq!(read["error"], "api");
        assert_eq!(read["message"], code);
        assert_eq!(read["retryable"], true);
        assert!(read["suggestion"].as_str().unwrap().contains("delay"));
        let write = RestError::Unconfirmed(Box::new(RestError::Rejected(code.into())));
        let write = KrakenError::from(write).to_json_envelope();
        assert_eq!(write["verify_first"], true);
        assert!(write.get("retryable").is_none());
    }

    /// Automation retries `network` and `rate_limit` and re-keys on `auth`, so
    /// a gateway page must never read as `parse` nor a throttle as `api`.
    #[test]
    fn a_rest_failure_keeps_the_category_automation_routes_on() {
        let category = |err: RestError| KrakenError::from(err).category();
        assert_eq!(
            category(RestError::Status {
                status: reqwest::StatusCode::BAD_GATEWAY,
                excerpt: "<html>".into(),
            }),
            ErrorCategory::Network
        );
        assert_eq!(
            category(RestError::Rejected("apiLimitExceeded".into())),
            ErrorCategory::RateLimit
        );
        assert_eq!(
            category(RestError::Rejected("EService:Throttled".into())),
            ErrorCategory::RateLimit
        );
        assert_eq!(
            category(RestError::Rejected("authenticationError".into())),
            ErrorCategory::Auth
        );
        assert_eq!(
            category(RestError::Signing("bad secret".into())),
            ErrorCategory::Auth
        );
        assert_eq!(
            category(RestError::Encode("Invalid X-Agent header".into())),
            ErrorCategory::Validation
        );
        assert_eq!(
            category(RestError::NotText {
                endpoint: "accountlogcsv",
                source: String::from_utf8(vec![0xff]).unwrap_err(),
            }),
            ErrorCategory::Parse
        );
    }

    /// Ambiguity takes precedence even when a rate limit leads the message.
    #[test]
    fn an_unconfirmed_rate_limit_leads_as_a_rate_limit() {
        let cause = RestError::Rejected("EAPI:Rate limit exceeded, EGeneral:Internal error".into());
        let err = KrakenError::from(RestError::Unconfirmed(Box::new(cause)));

        let envelope = err.to_json_envelope();

        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["retryable"], false);
        assert_eq!(envelope["verify_first"], true);
        assert!(envelope["suggestion"].as_str().unwrap().contains("state"));
    }

    /// An accepted write with an unreadable reply keeps its cause's category
    /// and tells the agent to verify, not resend.
    #[test]
    fn an_unconfirmed_rest_write_carries_verify_first() {
        let cause = RestError::Status {
            status: reqwest::StatusCode::BAD_GATEWAY,
            excerpt: "<html>".into(),
        };
        let err = KrakenError::from(RestError::Unconfirmed(Box::new(cause)));

        let envelope = err.to_json_envelope();

        assert_eq!(envelope["error"], "network");
        assert_eq!(envelope["verify_first"], true);
        let message = envelope["message"].as_str().unwrap();
        assert!(message.starts_with("Network error: HTTP 502"), "{message}");
        assert!(
            message.ends_with("verify its state before retrying"),
            "{message}"
        );
    }
}
