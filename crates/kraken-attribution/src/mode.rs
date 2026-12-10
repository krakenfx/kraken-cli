use crate::header::Header;
use kraken_contract::tool::Service;

/// The account a request serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "snake_case")]
pub enum Mode {
    /// A simulated account: paper fills on live market data.
    Paper,
    /// The real account.
    Live,
}

impl Header for Mode {
    const NAME: &'static str = "X-Kraken-Mode";
}

/// Where a service's mode comes from: the account its requests serve.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ModeRule {
    /// Serves this account wherever it runs.
    Fixed(Mode),
    /// Serves the active workspace's account, or `outside` without one.
    Workspace { outside: Mode },
}

impl From<Service> for ModeRule {
    fn from(service: Service) -> Self {
        match service {
            // Futures paper keeps one simulated account outside every workspace.
            Service::FuturesPaper => Self::Fixed(Mode::Paper),
            // Aliases of the workspace verbs; outside a workspace they run the
            // flat paper account.
            Service::Paper => Self::Workspace {
                outside: Mode::Paper,
            },
            // The only services a workspace routes to its own account.
            Service::Trade | Service::Account | Service::Workspace => Self::Workspace {
                outside: Mode::Live,
            },
            // Market data reaches no account, and a workspace never simulates
            // the rest: inside a paper one they still reach the real account.
            Service::Market
            | Service::Futures
            | Service::Funding
            | Service::Earn
            | Service::Auth
            | Service::Subaccount
            | Service::Feedback
            | Service::Websocket
            | Service::FuturesWs
            | Service::Utility => Self::Fixed(Mode::Live),
        }
    }
}

impl ModeRule {
    pub(crate) const fn fixed(self) -> Option<Mode> {
        match self {
            Self::Fixed(mode) => Some(mode),
            Self::Workspace { .. } => None,
        }
    }

    /// `workspace` is the active workspace's mode, `None` without one.
    pub(crate) fn resolve(self, workspace: Option<Mode>) -> Mode {
        match self {
            Self::Fixed(mode) => mode,
            Self::Workspace { outside } => workspace.unwrap_or(outside),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paper_verb_in_a_live_workspace_is_live() {
        let rule = ModeRule::from(Service::Paper);

        assert_eq!(rule.resolve(Some(Mode::Live)), Mode::Live);
    }

    #[test]
    fn a_paper_verb_outside_any_workspace_is_paper() {
        assert_eq!(ModeRule::from(Service::Paper).resolve(None), Mode::Paper);
    }

    #[test]
    fn a_futures_command_in_a_paper_workspace_is_live() {
        let rule = ModeRule::from(Service::Futures);

        assert_eq!(rule.resolve(Some(Mode::Paper)), Mode::Live);
    }

    #[test]
    fn a_trading_verb_takes_the_workspace_mode() {
        let rule = ModeRule::from(Service::Trade);

        assert_eq!(rule.resolve(Some(Mode::Paper)), Mode::Paper);
    }

    #[test]
    fn a_futures_paper_command_in_a_live_workspace_is_paper() {
        let rule = ModeRule::from(Service::FuturesPaper);

        assert_eq!(rule.resolve(Some(Mode::Live)), Mode::Paper);
    }
}
