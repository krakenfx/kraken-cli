//! Entry points: [`run`] for the binary, [`dispatch`] for parsed commands, the
//! render-free [`execute_command`] for MCP. Each admits a command to one ledger
//! and gates it in order: workspace guard, key, live banner, then its question.

use super::{
    Command, Execute, attribution, streaming,
    workspace_guard::{self, LedgerScope},
};
use crate::{
    cli::AppContext,
    errors::Result,
    output::{CommandOutput, render},
};
use kraken_workspace::Ledger;

/// Run the parsed CLI: dispatch the subcommand, or print help when none was
/// given. The binary's single entry point into the library; keeps [`Command`]
/// and [`dispatch`] crate-internal.
pub async fn run(ctx: &AppContext, cli: crate::Cli) -> Result<()> {
    match cli.command {
        Some(command) => dispatch(ctx, command).await,
        None => {
            use clap::CommandFactory;
            crate::Cli::command().print_help()?;
            println!();
            Ok(())
        }
    }
}

/// Central dispatch: admit the command, then render what it returns. Streaming
/// commands wrote their own output as they ran and return
/// [`CommandOutput::inline`], which [`render`] prints nothing for.
pub async fn dispatch(ctx: &AppContext, command: Command) -> Result<()> {
    let out = admit(ctx, command).await?;
    render(ctx.format, &out);
    Ok(())
}

/// Refuses an inline invocation before admission: it would stream to stdout for
/// as long as it runs.
pub async fn execute_command(ctx: &AppContext, command: Command) -> Result<CommandOutput> {
    if command.renders_inline() {
        return Err(streaming::streaming_unsupported());
    }
    admit(ctx, command).await
}

async fn admit(ctx: &AppContext, command: Command) -> Result<CommandOutput> {
    let ctx = ctx.admitted(LedgerScope::of(ctx));
    judge(&ctx, &command)?;
    let attributed = attribution::for_command(&ctx, &command);
    command.execute(attributed.as_ref().unwrap_or(&ctx)).await
}

/// `command`, run inside the invocation that composed it, admitted to and
/// judged for the workspace `ctx` names. Its requests keep the composing
/// invocation's attribution, in that workspace's mode.
pub(super) async fn admit_composed(ctx: &AppContext, command: Command) -> Result<CommandOutput> {
    let ctx = attribution::in_admitted_scope(&ctx.admitted(LedgerScope::of(ctx)));
    judge(&ctx, &command)?;
    // Boxed: this runs the command tree from inside it, so its future would
    // otherwise contain itself.
    Box::pin(command.execute(&ctx)).await
}

fn judge(ctx: &AppContext, command: &Command) -> Result<()> {
    let scope = ctx.scope()?;
    workspace_guard::enforce(scope, command)?;
    let confirmation = command.confirmation(ctx)?;
    if confirmation.is_some() {
        ctx.venues
            .ensure_signed_in(command.classification().credentials)?;
    }
    // An unreadable workspace is the leaf's to report, after its own checks.
    if let Some(ledger) = scope.readable()
        && moves_real_money(command, ledger)
    {
        let account = ctx
            .venues
            .account_endpoint(command.classification().credentials);
        workspace_guard::announce_real_money(ledger, &account);
    }
    match confirmation {
        Some(confirmation) => confirmation.ask(ctx),
        None => Ok(()),
    }
}

pub(super) fn moves_real_money(command: &Command, ledger: &Ledger) -> bool {
    let leaf = command.classification();
    ledger.is_real_account()
        && (leaf.writes_the_real_account() || leaf.effect.is_paper_safe())
        && !command.validates_only()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::test_support::{offline_ctx, parse, test_key},
        errors::ErrorCategory,
    };
    use std::io::IsTerminal as _;
    use wiremock::MockServer;

    /// Refused for being a stream, not for its arguments: the leaf declares
    /// that it streams, so a schema that let `watch` through changes nothing.
    #[tokio::test]
    async fn a_watching_ticker_is_refused_to_a_render_free_caller() {
        let server = MockServer::start().await;
        let ctx = offline_ctx(Some(server.uri()), None);

        let refused = execute_command(&ctx, parse(&["ticker", "BTCUSD", "--watch", "5"])).await;

        let Err(err) = refused else {
            panic!("a tool call must never start a stream");
        };
        assert_eq!(
            err.to_string(),
            streaming::streaming_unsupported().to_string()
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// The ledger is read once, at admission: a promotion landing while the
    /// command runs cannot move it onto the real account half-way.
    #[tokio::test]
    async fn a_command_runs_on_the_ledger_it_was_admitted_to() {
        use crate::commands::test_support::admitted_at;
        use kraken_workspace::{CreateSpec, Ledger, WorkspaceMode, Workspaces};

        let server = MockServer::start().await;
        let root = tempfile::tempdir().unwrap();
        let workspaces = Workspaces::new(root.path());
        workspaces
            .create(
                CreateSpec {
                    name: "sim".parse().unwrap(),
                    capital: rust_decimal::Decimal::ONE_THOUSAND,
                    currency: "USD".into(),
                    mode: WorkspaceMode::Paper,
                    fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                    slippage_rate: rust_decimal::Decimal::ZERO,
                    allowed_pairs: None,
                },
                kraken_paper::spot::account::Origin::Cli,
            )
            .unwrap();
        let admitted = admitted_at(
            &offline_ctx(Some(server.uri()), Some(test_key("test-api-key"))),
            root.path(),
            Some("sim"),
        );
        let contract = kraken_workspace::manifest_path(root.path(), &"sim".parse().unwrap());
        let mut manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&contract).unwrap()).unwrap();
        manifest["mode"] = serde_json::json!("live");
        std::fs::write(&contract, manifest.to_string()).unwrap();

        let out = parse(&["open-orders"]).execute(&admitted).await.unwrap();

        assert!(matches!(
            Ledger::resolve(root.path(), Some(&"sim".parse().unwrap())).unwrap(),
            Ledger::Allocation(_)
        ));
        assert_eq!(out.data["workspace"], "sim");
        assert!(out.data.get("backing").is_none(), "{}", out.data);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// Both entry points ask before a confirming command runs, so an
    /// unanswered withdrawal never reaches the venue.
    #[tokio::test]
    async fn both_entry_points_ask_before_a_confirming_command_runs() {
        // A terminal would show the prompt and wait.
        if std::io::stdin().is_terminal() {
            return;
        }
        let server = MockServer::start().await;
        let ctx = offline_ctx(Some(server.uri()), Some(test_key("test-api-key")));
        let withdraw = || parse(&["withdraw", "BTC", "my-btc-wallet", "0.1"]);

        let dispatched = dispatch(&ctx, withdraw()).await;
        let executed = execute_command(&ctx, withdraw()).await.map(drop);

        for refused in [dispatched, executed] {
            let Err(err) = refused else {
                panic!("an unanswered confirmation must refuse the command");
            };
            assert_eq!(err.category(), ErrorCategory::Validation);
            assert!(err.to_string().contains("confirmation needed"), "{err}");
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }
}
