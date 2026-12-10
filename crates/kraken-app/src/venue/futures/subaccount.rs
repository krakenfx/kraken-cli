//! Subaccounts of the signed-in Futures account.

mod tables;

use crate::{
    errors::Result,
    venue::{Venue, rest_bridge},
};
use kraken_contract::futures::{self as args, BoolValue};
use kraken_rest::futures::{
    FuturesRest, Reply,
    account::{self as rest, SubaccountTrading, Subaccounts as Listed},
};

pub(crate) struct Subaccounts(pub(super) Venue<FuturesRest>);

impl Subaccounts {
    pub(crate) async fn list(&self) -> Result<Reply<Listed>> {
        self.0.sign(&rest::SubaccountsQuery {}).await
    }

    /// Whether the subaccount may trade.
    pub(crate) async fn status(
        &self,
        args: args::SubaccountStatus,
    ) -> Result<Reply<SubaccountTrading>> {
        let query = rest::SubaccountTradingQuery {
            subaccount_uid: rest_bridge::segment("subaccount_uid", args.subaccount_uid)?,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn set_status(
        &self,
        args: args::SetSubaccountStatus,
    ) -> Result<Reply<SubaccountTrading>> {
        let args::SetSubaccountStatus {
            subaccount_uid,
            trading_enabled,
        } = args;
        let request = rest::SetSubaccountTrading {
            subaccount_uid: rest_bridge::segment("subaccount_uid", subaccount_uid)?,
            trading_enabled: is_true(trading_enabled),
        };
        self.0.sign(&request).await
    }
}

fn is_true(value: BoolValue) -> bool {
    match value {
        BoolValue::True => true,
        BoolValue::False => false,
    }
}
