//! The Spot venue in the SDK's shape: one namespace per family, each method the
//! one place that names the backend serving it. A namespace is always there; a
//! call that signs fails at use when no key resolved, as the SDK's do.

mod account;
mod earn;
mod funding;
mod market;
mod subaccount;
mod trade;

use super::Venue;
use kraken_rest::spot::{SpotRest, account as account_reply, market as market_reply};
pub(crate) use market::{Market, TickerSelection};

// Bind the current backend's projected replies here so the output layer can
// accept an SDK reply with its own view when a venue method migrates.
macro_rules! rest_iso_views {
    ($($reply:ty),+ $(,)?) => {
        $(impl crate::output::IsoView for $reply {
            type View<'a> = <Self as kraken_rest::spot::IsoTimes>::View<'a>;

            fn iso_view(&self) -> Self::View<'_> {
                kraken_rest::spot::IsoTimes::with_iso_times(self)
            }
        })+
    };
}

rest_iso_views!(
    account_reply::OpenOrders,
    account_reply::ClosedOrders,
    account_reply::QueriedOrders,
    account_reply::TradesHistory,
    account_reply::QueriedFills,
    account_reply::Positions,
    account_reply::Ledger,
    account_reply::QueriedLedger,
    market_reply::Trades,
    market_reply::Spreads,
);

impl Venue<SpotRest> {
    pub(crate) fn market(&self) -> Market {
        Market(self.rest().clone())
    }

    pub(crate) fn account(&self) -> account::Account {
        account::Account(self.clone())
    }

    pub(crate) fn trade(&self) -> trade::Trade {
        trade::Trade(self.clone())
    }

    pub(crate) fn funding(&self) -> funding::Funding {
        funding::Funding(self.clone())
    }

    pub(crate) fn earn(&self) -> earn::Earn {
        earn::Earn(self.clone())
    }

    pub(crate) fn subaccounts(&self) -> subaccount::Subaccounts {
        subaccount::Subaccounts(self.clone())
    }
}
