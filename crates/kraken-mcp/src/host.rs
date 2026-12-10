//! Host side of the MCP seam: assembles the `kraken-mcp` server over
//! the command tree's tool surface and this binary's dispatch path. A tool call
//! crosses the seam as a typed `Command` — the same value the CLI's parser
//! produces — so tool and CLI behaviour cannot drift.
//!
//! Surface pins live in `tests/mcp_surface.rs` (snapshots of the real tool
//! surface plus the surface↔clap bijection); derivation is pinned in
//! `kraken-contract` and `kraken-mcp` against fixtures.

use crate::{
    ActiveWorkspace, GateMode, KrakenMcpServer, McpError, ServerConfig, ToolHost, ToolOutcome,
    ToolRegistry,
};
use kraken_app::{
    AppContext, LocalFiles,
    errors::{KrakenError, Result},
};
use kraken_attribution::McpClient;
use kraken_contract::{
    command::Command,
    tool::{Classification, Service, Surface},
};
use kraken_workspace::Ledger;
use std::{future::Future, sync::Arc};

pub async fn serve(
    ctx: &AppContext,
    services: &str,
    allow_dangerous: bool,
    local_files: LocalFiles,
) -> Result<()> {
    let active_services = crate::parse_services(services)?;

    // Discovery-time snapshot only: it shapes the advertised schema, which a
    // client caches. Per-call gating re-resolves the same rule through
    // `CliHost::gate_mode` so a promotion mid-session cannot leave a stale
    // relaxation in place.
    let ledger = kraken_app::active_ledger(ctx)?;
    let gate_mode = gate_mode_of(Ok(&ledger));
    let registry = ToolRegistry::build(
        Surface::shared(),
        &active_services,
        allow_dangerous,
        gate_mode,
    )?;

    let mcp_ctx = ctx.for_tool_server(local_files);

    let banner = ledger.workspace().map(|workspace| match workspace.mode() {
        kraken_workspace::WorkspaceMode::Paper => ActiveWorkspace::Paper {
            name: workspace.name().to_string(),
        },
        mode => ActiveWorkspace::Live {
            name: workspace.name().to_string(),
            mode: mode.to_string(),
        },
    });

    let server = KrakenMcpServer::new(
        registry,
        CliHost {
            ctx: Arc::new(mcp_ctx),
        },
        ServerConfig {
            allow_dangerous,
            allow_local_files: local_files == LocalFiles::RegularFiles,
            active_services,
            workspace: banner,
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            agent: kraken_app::telemetry::agent_client().to_string(),
            instance_id: kraken_app::telemetry::instance_id().to_string(),
        },
    );

    Ok(crate::serve_stdio(server).await?)
}

/// The binary's implementation of the MCP execution seam: dispatch one typed
/// command through the shared executor.
struct CliHost {
    ctx: Arc<AppContext>,
}

/// Whether a call reads the API keys, so the stored keys are read again first:
/// it can sign, as its leaf declares, or it reports which key is in use, as
/// `auth show` does. A call that does neither must not pay for a file read.
fn reads_the_keys(leaf: &Classification) -> bool {
    leaf.credentials.may_sign() || leaf.service == Service::Auth
}

impl ToolHost for CliHost {
    async fn execute(&self, command: Command, client: Option<McpClient>) -> ToolOutcome {
        // Reading config.toml is blocking file I/O. An unreadable file already
        // resolves to no stored key; a refresh that panicked fails the call
        // too, never falling back to the startup keys, which can be stale.
        let refreshed = if reads_the_keys(&command.classification()) {
            let shared = Arc::clone(&self.ctx);
            let refresh =
                move || shared.with_current_stored_keys(&kraken_app::config::stored_keys());
            match tokio::task::spawn_blocking(refresh).await {
                Ok(refreshed) => Some(refreshed),
                Err(error) => {
                    tracing::warn!(%error, "the stored-key refresh failed");
                    return ToolOutcome::Failure(
                        KrakenError::Config(
                            "Could not refresh the stored API keys. Retry the call.".into(),
                        )
                        .to_json_envelope(),
                    );
                }
            }
        } else {
            None
        };
        let ctx = refreshed
            .as_ref()
            .unwrap_or(self.ctx.as_ref())
            .for_tool_call(client);
        // Type-erased deliberately: the executor's future spans every leaf of
        // the command tree, and naming it here would bloat this crate's own
        // future for no gain; the `dyn` boundary keeps the seam one pointer wide.
        let executing: std::pin::Pin<
            Box<
                dyn Future<Output = kraken_app::errors::Result<kraken_app::output::CommandOutput>>
                    + Send,
            >,
        > = Box::pin(kraken_app::execute_command(&ctx, command));
        match executing.await {
            Ok(output) => ToolOutcome::Success(output.data),
            Err(e) => ToolOutcome::Failure(e.to_json_envelope()),
        }
    }

    fn gate_mode(&self) -> GateMode {
        gate_mode_of(kraken_app::active_ledger(&self.ctx).as_ref())
    }
}

/// The gate a resolved ledger calls for. Only a paper workspace relaxes the
/// mode-routed trading verbs; anything else — no workspace, a live workspace,
/// or a workspace that cannot be read — gates like the real account.
fn gate_mode_of(ledger: std::result::Result<&Ledger, &KrakenError>) -> GateMode {
    match ledger {
        Ok(Ledger::Simulated(_)) => GateMode::Paper,
        Ok(Ledger::Account(_) | Ledger::Allocation(_)) | Err(_) => GateMode::Master,
    }
}

/// The MCP front-end's envelope mapping: assembly refusals are agent guidance
/// (`validation`), and transport failures are local configuration faults.
impl From<McpError> for KrakenError {
    fn from(err: McpError) -> Self {
        match err {
            McpError::Validation(what) => KrakenError::Validation(what),
            McpError::Transport(what) => KrakenError::Config(what),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(tool: &str) -> Classification {
        Surface::shared()
            .command(tool, serde_json::Map::new())
            .expect("callable with no arguments")
            .classification()
    }

    /// Signs only in a live workspace, yet a key rotated mid-session must
    /// still be the one it signs with there.
    #[test]
    fn a_workspace_read_reads_the_keys_again() {
        assert!(reads_the_keys(&leaf("kraken_workspace_status")));
    }

    /// It never signs, but it reports which key is in use, which must be the
    /// one on disk now.
    #[test]
    fn auth_show_reads_the_keys_again() {
        assert!(reads_the_keys(&leaf("kraken_auth_show")));
    }
}
