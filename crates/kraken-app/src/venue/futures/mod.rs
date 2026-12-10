//! The Futures venue in the SDK's shape (`market`, `account`, `trade`), plus
//! funding and subaccounts as the Spot venue splits them. A call that signs
//! fails at use when no key resolved.

mod account;
mod funding;
mod market;
mod subaccount;
mod trade;

use super::Venue;
use crate::output::{OwnTable, Table};
use kraken_rest::futures::{FuturesRest, Reply};
pub(crate) use market::Market;

impl Venue<FuturesRest> {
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

    pub(crate) fn subaccounts(&self) -> subaccount::Subaccounts {
        subaccount::Subaccounts(self.clone())
    }
}

/// The envelope (`result`, `serverTime`) rides the JSON; the table is the
/// body's.
impl<T: OwnTable> OwnTable for Reply<T> {
    fn table(&self) -> Table {
        self.body.table()
    }
}
