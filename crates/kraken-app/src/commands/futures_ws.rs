//! `kraken futures ws`: one Futures WS v1 feed, streamed to stdout through the
//! same runtime as the Spot streams until shutdown, a closed stdout, or the
//! feed giving up.

use super::Execute;
use crate::{
    cli::AppContext, errors::Result, output::CommandOutput, sink::stdout::StdoutSink, stream,
};
use kraken_contract::futures_ws::FuturesWsCommand;

impl Execute for FuturesWsCommand {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let (client, events) = ctx.venues.futures_feed(&self)?;
        stream::run_feed(events, StdoutSink::new(ctx.format), client).await?;
        Ok(CommandOutput::inline())
    }

    fn renders_inline(&self) -> bool {
        true
    }
}
