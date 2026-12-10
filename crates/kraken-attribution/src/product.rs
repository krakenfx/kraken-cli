use crate::header::Header;
use kraken_contract::tool::Service;

/// The trading product a command serves.
#[derive(Clone, Copy, Debug, strum::Display)]
#[strum(serialize_all = "snake_case")]
pub(crate) enum Product {
    Spot,
    Futures,
}

impl From<Service> for Product {
    fn from(service: Service) -> Self {
        match service {
            Service::Futures | Service::FuturesPaper | Service::FuturesWs => Self::Futures,
            Service::Market
            | Service::Account
            | Service::Trade
            | Service::Paper
            | Service::Workspace
            | Service::Funding
            | Service::Earn
            | Service::Auth
            | Service::Subaccount
            | Service::Feedback
            | Service::Websocket
            | Service::Utility => Self::Spot,
        }
    }
}

impl Header for Product {
    const NAME: &'static str = "X-Kraken-Product";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_futures_service_names_futures() {
        for service in [Service::Futures, Service::FuturesPaper, Service::FuturesWs] {
            assert_eq!(Product::from(service).to_string(), "futures", "{service:?}");
        }
    }
}
