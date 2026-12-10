use crate::{FrontEnd, InvocationId, Mode, ModeRule, Product, header::pair};
use kraken_contract::tool::{Classification, ToolName};

/// What a request tells the venue about the command that sent it.
#[derive(Clone, Debug)]
pub struct Attribution {
    invocation: InvocationId,
    front_end: FrontEnd,
    command: ToolName,
    product: Product,
    rule: ModeRule,
    /// The account the command acts on. `None` until a workspace-following
    /// rule is resolved: its requests then name no mode.
    mode: Option<Mode>,
}

impl Attribution {
    /// Every attribution derived from this one keeps `invocation`.
    pub fn new(leaf: Classification, front_end: FrontEnd, invocation: InvocationId) -> Self {
        let rule = ModeRule::from(leaf.service);
        Self {
            invocation,
            front_end,
            command: ToolName::from(leaf.path),
            product: leaf.service.into(),
            mode: rule.fixed(),
            rule,
        }
    }

    /// Whether the mode depends on the active workspace, so a caller reads
    /// the manifest only when it does.
    pub fn follows_workspace(&self) -> bool {
        self.rule.fixed().is_none()
    }

    /// `workspace` is the active workspace's mode, `None` without one.
    #[must_use]
    pub fn in_workspace(self, workspace: Option<Mode>) -> Self {
        Self {
            mode: Some(self.rule.resolve(workspace)),
            ..self
        }
    }

    /// The active workspace could not be read: a mode that follows it names
    /// nothing, not the previous scope's.
    #[must_use]
    pub fn in_unknown_workspace(self) -> Self {
        Self {
            mode: self.rule.fixed(),
            ..self
        }
    }

    /// For a command that addresses an account by name, not the one it runs
    /// in.
    #[must_use]
    pub fn acting_on(self, mode: Mode) -> Self {
        Self {
            mode: Some(mode),
            ..self
        }
    }

    /// An unsigned request names the account the command acts on.
    pub fn public_headers(&self) -> Vec<(String, String)> {
        self.headers(self.mode)
    }

    /// A signed request reaches the real account, whatever account the command
    /// acts on.
    pub fn signed_headers(&self) -> Vec<(String, String)> {
        self.headers(Some(Mode::Live))
    }

    fn headers(&self, mode: Option<Mode>) -> Vec<(String, String)> {
        [
            Some(pair(&self.command)),
            Some(pair(&self.product)),
            mode.as_ref().map(pair),
            Some(pair(&self.invocation)),
            Some(pair(&self.front_end)),
            match &self.front_end {
                FrontEnd::Mcp(Some(client)) => Some(pair(client)),
                FrontEnd::Mcp(None) | FrontEnd::Cli | FrontEnd::Shell => None,
            },
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::McpClient;
    use kraken_contract::tool::{CommandPath, Credentials, Effect, Service};
    use uuid::Uuid;

    const RUN: &str = "00000000-0000-0000-0000-000000000001";

    fn header(name: &str, value: &str) -> (String, String) {
        (name.to_owned(), value.to_owned())
    }

    fn attribution(service: Service, front_end: FrontEnd) -> Attribution {
        let leaf = Classification {
            path: CommandPath::new(&["market"], "ticker"),
            service,
            effect: Effect::ReadOnly,
            credentials: Credentials::None,
        };
        Attribution::new(leaf, front_end, InvocationId::from(Uuid::from_u128(1)))
    }

    #[test]
    fn the_headers_name_the_command_its_run_and_its_front_end() {
        assert_eq!(
            attribution(Service::Market, FrontEnd::Cli).public_headers(),
            [
                header("X-Kraken-Command", "kraken_ticker"),
                header("X-Kraken-Product", "spot"),
                header("X-Kraken-Mode", "live"),
                header("X-Kraken-Invocation-Id", RUN),
                header("X-Kraken-Front-End", "cli"),
            ]
        );
    }

    #[test]
    fn a_tool_call_names_the_client_that_made_it() {
        let client = McpClient::try_from("claude-code").unwrap();

        let headers = attribution(Service::Market, FrontEnd::Mcp(Some(client))).public_headers();

        assert!(headers.contains(&header("X-Kraken-Front-End", "mcp")));
        assert!(headers.contains(&header("X-Kraken-Mcp-Client", "claude-code")));
    }

    #[test]
    fn an_unnamed_client_sends_no_client_header() {
        let headers = attribution(Service::Market, FrontEnd::Mcp(None)).public_headers();

        assert!(
            headers
                .iter()
                .all(|(name, _)| name != "X-Kraken-Mcp-Client")
        );
    }

    #[test]
    fn a_signed_request_is_live_while_the_command_acts_on_paper() {
        let attribution = attribution(Service::Trade, FrontEnd::Cli).acting_on(Mode::Paper);

        assert!(
            attribution
                .signed_headers()
                .contains(&header("X-Kraken-Mode", "live"))
        );
    }

    #[test]
    fn an_unresolved_mode_sends_no_mode_header() {
        let headers = attribution(Service::Trade, FrontEnd::Cli).public_headers();

        assert!(headers.iter().all(|(name, _)| name != "X-Kraken-Mode"));
    }

    // A rescope re-derives the mode, so an account named earlier is dropped.
    #[test]
    fn resolving_a_fixed_mode_drops_a_named_account() {
        let headers = attribution(Service::Market, FrontEnd::Cli)
            .acting_on(Mode::Paper)
            .in_workspace(None)
            .public_headers();

        assert!(headers.contains(&header("X-Kraken-Mode", "live")));
    }

    #[test]
    fn an_unreadable_rescope_drops_the_previous_scopes_mode() {
        let headers = attribution(Service::Trade, FrontEnd::Cli)
            .in_workspace(None)
            .in_unknown_workspace()
            .public_headers();

        assert!(headers.iter().all(|(name, _)| name != "X-Kraken-Mode"));
    }
}
