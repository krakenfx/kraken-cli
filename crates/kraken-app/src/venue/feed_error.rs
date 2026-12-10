//! The futures feed's failures in the published error taxonomy.

use crate::errors::KrakenError;
use kraken_ws::futures::{FeedError, SigningFailed};

/// Every way a futures feed ends is `websocket`, but a key the signer refused.
impl From<FeedError> for KrakenError {
    fn from(err: FeedError) -> Self {
        match err {
            FeedError::Signing(SigningFailed(reason)) => Self::Auth(reason),
            // The published message nests the last dial failure as its own
            // envelope text.
            FeedError::DialExhausted {
                attempts,
                last_error,
            } => Self::websocket(format!(
                "Connection failed after {attempts} reconnect attempts: {}",
                Self::websocket(last_error.to_string())
            )),
            err @ (FeedError::ConnectionLost { .. }
            | FeedError::Venue(_)
            | FeedError::SubscribeSend(_)
            | FeedError::ChallengeSend(_)
            | FeedError::SignedSubscribeSend(_)
            | FeedError::ChallengeRejected(_)
            | FeedError::ClosedBeforeChallenge
            | FeedError::ChallengeStream(_)
            | FeedError::ChallengeTimeout) => Self::websocket(err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_core::ErrorCategory;

    /// A futures feed that never reached its host nests the last dial failure
    /// in its message.
    #[test]
    fn a_futures_feed_that_spent_its_budget_dialing_keeps_its_message() {
        let refused = kraken_core::Error::Transport("IO error: Connection refused".into());
        let err = KrakenError::from(FeedError::DialExhausted {
            attempts: 12,
            last_error: refused.into(),
        });
        assert_eq!(err.category(), ErrorCategory::WebSocket);
        assert_eq!(
            err.to_string(),
            "WebSocket error: Connection failed after 12 reconnect attempts: WebSocket error: IO \
             error: Connection refused"
        );
    }

    #[test]
    fn a_futures_feed_that_kept_dropping_keeps_its_message() {
        let err = KrakenError::from(FeedError::ConnectionLost { attempts: 12 });
        assert_eq!(err.category(), ErrorCategory::WebSocket);
        assert_eq!(
            err.to_string(),
            "WebSocket error: Futures WS connection lost after 12 reconnect attempts"
        );
    }

    #[test]
    fn a_challenge_the_key_cannot_sign_is_auth() {
        let err = KrakenError::from(FeedError::Signing(SigningFailed("HMAC key error".into())));
        assert_eq!(err.category(), ErrorCategory::Auth);
    }
}
