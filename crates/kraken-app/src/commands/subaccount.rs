//! Subaccount management commands.

use super::{Confirmation, Execute};
use crate::{cli::AppContext, errors::Result, output::CommandOutput};
use kraken_contract::subaccount::{Create, SubaccountCommand, Transfer};

impl Execute for Create {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().subaccounts().create(self).await?)
    }
}

impl Execute for Transfer {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().subaccounts().transfer(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(Some(Confirmation::new(format!(
            "Transfer {} {} from {} to {}?",
            self.amount, self.asset, self.from, self.to
        ))))
    }
}

delegate_execute!(SubaccountCommand { Create, Transfer });
