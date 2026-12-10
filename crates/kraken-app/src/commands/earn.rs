//! Earn (staking) commands.

use super::{Confirmation, Execute};
use crate::{cli::AppContext, errors::Result, output::CommandOutput};
use kraken_contract::earn::{
    Allocate, AllocateStatus, Allocations, Deallocate, DeallocateStatus, EarnCommand, Strategies,
};

impl Execute for Allocate {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().earn().allocate(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(Some(Confirmation::new(format!(
            "Allocate {} to earn strategy {}?",
            self.amount, self.strategy_id
        ))))
    }
}

impl Execute for Deallocate {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().earn().deallocate(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(Some(Confirmation::new(format!(
            "Deallocate {} from earn strategy {}?",
            self.amount, self.strategy_id
        ))))
    }
}

impl Execute for AllocateStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().earn().allocate_status(self).await?)
    }
}

impl Execute for DeallocateStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().earn().deallocate_status(self).await?)
    }
}

impl Execute for Strategies {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().earn().strategies(self).await?)
    }
}

impl Execute for Allocations {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().earn().allocations(self).await?)
    }
}

delegate_execute!(EarnCommand {
    Allocate,
    Deallocate,
    AllocateStatus,
    DeallocateStatus,
    Strategies,
    Allocations
});
