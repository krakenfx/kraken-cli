//! Funding commands: deposits, withdrawals, wallet transfers.

use super::{Confirmation, Execute};
use crate::{cli::AppContext, errors::Result, output::CommandOutput};
use kraken_contract::funding::{
    DepositAddresses, DepositCommand, DepositMethods, DepositStatus, WalletTransfer, Withdraw,
    WithdrawalAddresses, WithdrawalCancel, WithdrawalCommand, WithdrawalInfo, WithdrawalMethods,
    WithdrawalStatus,
};

impl Execute for DepositMethods {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().deposit_methods(self).await?)
    }
}

impl Execute for DepositAddresses {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().deposit_addresses(self).await?)
    }
}

impl Execute for DepositStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().deposit_status(self).await?)
    }
}

impl Execute for WithdrawalMethods {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().withdrawal_methods(self).await?)
    }
}

impl Execute for WithdrawalAddresses {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(
            &ctx.venues
                .spot()
                .funding()
                .withdrawal_addresses(self)
                .await?,
        )
    }
}

impl Execute for WithdrawalInfo {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().withdrawal_info(self).await?)
    }
}

impl Execute for Withdraw {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().withdraw(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(Some(Confirmation::new(format!(
            "Withdraw {} {} to key '{}'?",
            self.amount, self.asset, self.key
        ))))
    }
}

impl Execute for WithdrawalStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().withdrawal_status(self).await?)
    }
}

impl Execute for WithdrawalCancel {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().cancel_withdrawal(self).await?)
    }
}

impl Execute for WalletTransfer {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().funding().wallet_transfer(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(Some(Confirmation::new(format!(
            "Transfer {} {} from {} to {}?",
            self.amount, self.asset, self.from, self.to
        ))))
    }
}

delegate_execute!(DepositCommand {
    Methods,
    Addresses,
    Status
});
delegate_execute!(WithdrawalCommand {
    Methods,
    Addresses,
    Info,
    Status,
    Cancel
});
