//! One-command demo composed from ordinary workspaces and sessions.
//!
//! Reuse never re-funds the paper workspace, and every created artifact remains
//! manageable through the standard command surface.

use super::Execute;
use crate::{cli::AppContext, errors::Result, logging::HANDOFF_TARGET, output::CommandOutput};
use kraken_contract::{
    command::Command, playground::PlaygroundCommand, session::SessionCommand, value_types::CliWire,
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// The demo workspace's fixed identity: one well-known name, paper, seeded
/// once. Reuse never re-funds — the account's history is the demo's value.
const PLAYGROUND_WORKSPACE: &str = "playground";
/// The demo account's one-time seed, in [`PLAYGROUND_CURRENCY`].
const PLAYGROUND_CAPITAL: Decimal = dec!(10_000);
const PLAYGROUND_CURRENCY: &str = "USD";

impl Execute for PlaygroundCommand {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        demo(&self, ctx).await?;
        Ok(CommandOutput::inline())
    }

    /// A session start: it streams for the whole window.
    fn renders_inline(&self) -> bool {
        true
    }
}

/// Run in the user's prepared demo workspace so its fee model is explicit.
pub(crate) async fn demo(args: &PlaygroundCommand, ctx: &AppContext) -> Result<()> {
    let name: kraken_workspace::WorkspaceName = PLAYGROUND_WORKSPACE.parse()?;
    super::workspace::require_paper_workspace(ctx, &name, PLAYGROUND_CAPITAL, PLAYGROUND_CURRENCY)?;

    // The demo's guidance is a stderr log event — stdout carries the session's own
    // machine-parseable stream: the lifecycle lines (session_started /
    // session_stopped) and the live tape echo between them. The trade example
    // names the first recorded symbol: a fill on an unrecorded pair would
    // leave the window without marks to score it by.
    let symbol = args.symbols.first().map_or("BTC/USD", String::as_str);
    tracing::info!(
        target: HANDOFF_TARGET,
        workspace = PLAYGROUND_WORKSPACE,
        watch = super::recipe::WATCH_HINT,
        status = super::recipe::STATUS_HINT,
        trade = %format_args!("kraken order buy {symbol} 0.001 --type market --reason \"...\""),
        stop = super::recipe::STOP_HINT,
        "playground handoff: set KRAKEN_WORKSPACE to the workspace to watch or trade the session"
    );

    let start = kraken_contract::session::Start::demo(
        args.symbols.clone(),
        args.template.as_wire(),
        args.window.clone(),
    );
    // The demo threads its workspace explicitly — no env required — by
    // rescoping the context exactly like a `--workspace playground` line.
    let scoped = ctx.rescoped(Some(PLAYGROUND_WORKSPACE.to_string()));
    super::executor::admit_composed(&scoped, Command::Session(SessionCommand::Start(start)))
        .await?;
    Ok(())
}
