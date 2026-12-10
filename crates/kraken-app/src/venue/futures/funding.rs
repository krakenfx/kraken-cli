//! Transfers between the Futures wallets and to Spot. A move is never resent
//! after a lost reply: a resend would move the funds twice.

mod tables;

use crate::{errors::Result, venue::Venue};
use kraken_contract::futures as args;
use kraken_rest::futures::{
    FuturesRest, Reply,
    account::{Acknowledged, TransfersQuery},
    transfers::{self as rest, Withdrawn},
};
use tables::Transfers;

pub(crate) struct Funding(pub(super) Venue<FuturesRest>);

impl Funding {
    pub(crate) async fn transfers(&self) -> Result<Transfers> {
        Ok(Transfers(self.0.sign(&TransfersQuery::default()).await?))
    }

    /// From the Futures wallet to the Spot wallet.
    pub(crate) async fn withdraw_to_spot(&self, args: args::Transfer) -> Result<Reply<Withdrawn>> {
        let args::Transfer { amount, currency } = args;
        let request = rest::WithdrawToSpot {
            amount: amount.into(),
            currency,
            source_wallet: None,
        };
        self.0.sign(&request).await
    }

    pub(crate) async fn wallet_transfer(
        &self,
        args: args::WalletTransfer,
    ) -> Result<Reply<Acknowledged>> {
        let args::WalletTransfer {
            from_account,
            to_account,
            unit,
            amount,
        } = args;
        let request = rest::WalletTransfer {
            amount: amount.into(),
            from_account,
            to_account,
            unit,
        };
        self.0.sign(&request).await
    }
}
