//! Subaccounts of the signed-in Spot account.

use crate::{
    errors::Result,
    venue::{Venue, rest_bridge},
};
use kraken_contract::subaccount as args;
use kraken_rest::spot::{SpotRest, subaccount as rest, subaccount::AccountTransferred};

pub(crate) struct Subaccounts(pub(super) Venue<SpotRest>);

impl Subaccounts {
    /// Whether the venue created the subaccount.
    pub(crate) async fn create(&self, args: args::Create) -> Result<bool> {
        let args::Create { username, email } = args;
        self.0
            .sign(&rest::CreateSubaccount { username, email })
            .await
    }

    pub(crate) async fn transfer(&self, args: args::Transfer) -> Result<AccountTransferred> {
        let args::Transfer {
            asset,
            amount,
            from,
            to,
            asset_class,
        } = args;
        let request = rest::AccountTransfer {
            amount: amount.into(),
            asset_class: asset_class.map(rest_bridge::asset_class),
            asset,
            from,
            to,
        };
        self.0.sign(&request).await
    }
}
