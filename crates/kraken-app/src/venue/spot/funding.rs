//! Deposits, withdrawals and wallet transfers on the signed-in Spot account.

use crate::{
    errors::Result,
    venue::{Venue, rest_bridge},
};
use kraken_contract::funding as args;
use kraken_rest::spot::{
    SpotRest, funding as rest,
    funding::{
        DepositAddress, DepositMethod, Deposits, TransferRef, WithdrawAddress, WithdrawMethod,
        WithdrawQuote, Withdrawals,
    },
};

pub(crate) struct Funding(pub(super) Venue<SpotRest>);

impl Funding {
    pub(crate) async fn deposit_methods(
        &self,
        args: args::DepositMethods,
    ) -> Result<Vec<DepositMethod>> {
        let args::DepositMethods {
            asset,
            asset_class,
            rebase,
        } = args;
        let query = rest::DepositMethodsQuery {
            asset,
            aclass: asset_class.map(rest_bridge::asset_class),
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn deposit_addresses(
        &self,
        args: args::DepositAddresses,
    ) -> Result<Vec<DepositAddress>> {
        let args::DepositAddresses {
            asset,
            method,
            new,
            asset_class,
            amount,
        } = args;
        let query = rest::DepositAddressesQuery {
            asset,
            method,
            new,
            aclass: asset_class.map(rest_bridge::asset_class),
            amount: amount.map(|amount| amount.to_string()),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn deposit_status(&self, args: args::DepositStatus) -> Result<Deposits> {
        let query = rest::DepositStatusQuery {
            filter: transfer_filter(args.filter),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn withdrawal_methods(
        &self,
        args: args::WithdrawalMethods,
    ) -> Result<Vec<WithdrawMethod>> {
        let args::WithdrawalMethods {
            asset,
            asset_class,
            network,
            rebase,
        } = args;
        let query = rest::WithdrawMethodsQuery {
            asset,
            aclass: asset_class.map(rest_bridge::asset_class),
            network,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn withdrawal_addresses(
        &self,
        args: args::WithdrawalAddresses,
    ) -> Result<Vec<WithdrawAddress>> {
        let args::WithdrawalAddresses {
            asset,
            asset_class,
            method,
            key,
            verified,
        } = args;
        let query = rest::WithdrawAddressesQuery {
            asset,
            aclass: asset_class.map(rest_bridge::asset_class),
            method,
            key,
            verified,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn withdrawal_info(
        &self,
        args: args::WithdrawalInfo,
    ) -> Result<WithdrawQuote> {
        let args::WithdrawalInfo { asset, key, amount } = args;
        let query = rest::WithdrawInfoQuery {
            asset,
            key,
            amount: amount.into(),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn withdraw(&self, args: args::Withdraw) -> Result<TransferRef> {
        let args::Withdraw {
            asset,
            key,
            amount,
            asset_class,
            address,
            max_fee,
            rebase,
        } = args;
        let request = rest::Withdraw {
            amount: amount.into(),
            max_fee: max_fee.map(Into::into),
            aclass: asset_class.map(rest_bridge::asset_class),
            address,
            rebase_multiplier: rest_bridge::rebase(&rebase),
            asset,
            key,
        };
        self.0.sign(&request).await
    }

    pub(crate) async fn withdrawal_status(
        &self,
        args: args::WithdrawalStatus,
    ) -> Result<Withdrawals> {
        let query = rest::WithdrawStatusQuery {
            filter: transfer_filter(args.filter),
        };
        self.0.sign(&query).await
    }

    /// Whether the venue accepted the cancellation.
    pub(crate) async fn cancel_withdrawal(&self, args: args::WithdrawalCancel) -> Result<bool> {
        let args::WithdrawalCancel { asset, refid } = args;
        self.0.sign(&rest::WithdrawCancel { asset, refid }).await
    }

    pub(crate) async fn wallet_transfer(&self, args: args::WalletTransfer) -> Result<TransferRef> {
        let args::WalletTransfer {
            asset,
            amount,
            from,
            to,
        } = args;
        let request = rest::WalletTransfer {
            amount: amount.into(),
            asset,
            from,
            to,
        };
        self.0.sign(&request).await
    }
}

fn transfer_filter(filter: args::FundingStatusFilter) -> rest::TransferFilter {
    let args::FundingStatusFilter {
        asset,
        asset_class,
        method,
        start,
        end,
        cursor,
        limit,
        rebase,
    } = filter;
    rest::TransferFilter {
        asset,
        aclass: asset_class.map(rest_bridge::asset_class),
        method,
        start,
        end,
        cursor,
        limit,
        rebase_multiplier: rest_bridge::rebase(&rebase),
    }
}
