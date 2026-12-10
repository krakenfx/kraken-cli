//! The prompt: which account the next line trades.

use kraken_app::AppContext;

/// The prompt says which account this shell trades: the scoped
/// workspace and its mode, or the real account. A workspace whose contract
/// cannot be read still shows its name — the first command will surface the
/// real error.
pub(crate) fn scope_prompt(ctx: &AppContext) -> String {
    match ctx.workspace.as_deref() {
        None => "kraken [live]> ".to_string(),
        Some(name) => match kraken_app::active_ledger(ctx) {
            Ok(ledger) => match ledger.workspace() {
                Some(workspace) => format!("kraken [{name}:{}]> ", workspace.mode()),
                None => format!("kraken [{name}]> "),
            },
            Err(_) => format!("kraken [{name}]> "),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use kraken_app::{config, telemetry::ClientIdentity};

    fn context(argv: &[&str]) -> AppContext {
        let cli = kraken_app::Cli::try_parse_from(argv).expect("invocation parses");
        let identity = ClientIdentity::new("direct", "00000000-0000-4000-8000-000000000000");
        AppContext::from_cli(&cli, identity, &config::StoredKeys::default())
            .expect("context resolves")
    }

    /// The prompt is the shell's always-on mode visibility — pinned.
    #[test]
    fn prompt_names_the_scope_and_mode() {
        assert_eq!(scope_prompt(&context(&["kraken"])), "kraken [live]> ");

        let scoped = context(&["kraken", "--workspace", "ghost"]);
        assert_eq!(
            scope_prompt(&scoped),
            "kraken [ghost]> ",
            "an unreadable contract still names the scope"
        );
    }
}
