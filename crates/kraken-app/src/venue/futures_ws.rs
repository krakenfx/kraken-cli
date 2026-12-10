//! The Futures WS v1 feeds: which feed a `futures ws` command streams, and the
//! challenge signer its private feeds subscribe with.

use kraken_contract::{futures_ws::FuturesWsCommand, tool::Classified};
use kraken_rest::{RestError, futures::FuturesAccount};
use kraken_ws::futures::{ChallengeSigner, FeedName, SigningFailed};

/// One `futures ws` command's feed.
pub(super) enum FeedRequest<'a> {
    Public {
        feed: FeedName,
        products: &'a [String],
    },
    /// Subscribed with the futures key's signed challenge.
    Private { feed: FeedName },
}

impl<'a> FeedRequest<'a> {
    /// The leaf's own contract credentials decide, so a new private feed
    /// cannot subscribe unsigned.
    fn of<T: Classified>(_leaf: &T, feed: FeedName, products: &'a [String]) -> Self {
        if T::CREDENTIALS.may_sign() {
            Self::Private { feed }
        } else {
            Self::Public { feed, products }
        }
    }
}

impl<'a> From<&'a FuturesWsCommand> for FeedRequest<'a> {
    fn from(command: &'a FuturesWsCommand) -> Self {
        match command {
            FuturesWsCommand::Ticker(leaf) => Self::of(leaf, FeedName::Ticker, &leaf.markets),
            FuturesWsCommand::Trades(leaf) => Self::of(leaf, FeedName::Trade, &leaf.markets),
            FuturesWsCommand::Book(leaf) => Self::of(leaf, FeedName::Book, &leaf.markets),
            FuturesWsCommand::Fills(leaf) => Self::of(leaf, FeedName::Fills, &[]),
            FuturesWsCommand::OpenOrders(leaf) => Self::of(leaf, FeedName::OpenOrders, &[]),
            FuturesWsCommand::OpenPositions(leaf) => Self::of(leaf, FeedName::OpenPositions, &[]),
            FuturesWsCommand::Balances(leaf) => {
                Self::of(leaf, FeedName::AccountBalancesAndMargins, &[])
            }
            FuturesWsCommand::Notifications(leaf) => {
                Self::of(leaf, FeedName::NotificationsAuth, &[])
            }
            FuturesWsCommand::AccountLog(leaf) => Self::of(leaf, FeedName::AccountLog, &[]),
        }
    }
}

/// Signs a private feed's challenge with the futures account's key.
pub(super) struct FuturesChallengeSigner(pub(super) FuturesAccount);

impl ChallengeSigner for FuturesChallengeSigner {
    fn api_key(&self) -> &str {
        self.0.auth().key()
    }

    fn sign(&self, challenge: &str) -> Result<String, SigningFailed> {
        kraken_rest::futures::sign_challenge(challenge, self.0.auth()).map_err(|error| {
            SigningFailed(match error {
                RestError::Signing(reason) => reason,
                other => other.to_string(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_contract::futures_ws;

    fn feed(command: &FuturesWsCommand) -> FeedName {
        match FeedRequest::from(command) {
            FeedRequest::Public { feed, .. } | FeedRequest::Private { feed } => feed,
        }
    }

    /// The wire names are Kraken's feed names; a wrong one subscribes to
    /// nothing and the stream stays silent.
    #[test]
    fn every_command_subscribes_to_its_kraken_feed() {
        let cases = [
            (
                FuturesWsCommand::Ticker(futures_ws::Ticker { markets: vec![] }),
                FeedName::Ticker,
                "ticker",
            ),
            (
                FuturesWsCommand::Trades(futures_ws::Trades { markets: vec![] }),
                FeedName::Trade,
                "trade",
            ),
            (
                FuturesWsCommand::Book(futures_ws::Book { markets: vec![] }),
                FeedName::Book,
                "book",
            ),
            (
                FuturesWsCommand::Fills(futures_ws::Fills {}),
                FeedName::Fills,
                "fills",
            ),
            (
                FuturesWsCommand::OpenOrders(futures_ws::OpenOrders {}),
                FeedName::OpenOrders,
                "open_orders",
            ),
            (
                FuturesWsCommand::OpenPositions(futures_ws::OpenPositions {}),
                FeedName::OpenPositions,
                "open_positions",
            ),
            (
                FuturesWsCommand::Balances(futures_ws::Balances {}),
                FeedName::AccountBalancesAndMargins,
                "account_balances_and_margins",
            ),
            (
                FuturesWsCommand::Notifications(futures_ws::Notifications {}),
                FeedName::NotificationsAuth,
                "notifications_auth",
            ),
            (
                FuturesWsCommand::AccountLog(futures_ws::AccountLog {}),
                FeedName::AccountLog,
                "account_log",
            ),
        ];
        for (command, expected, wire) in cases {
            let actual = feed(&command);
            assert_eq!(actual, expected);
            assert_eq!(actual.wire_name(), wire);
        }
    }
}
