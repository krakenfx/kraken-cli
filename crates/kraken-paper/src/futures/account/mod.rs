//! `AccountNamespace`: what the paper account holds and how it is doing.
//! Reached through `FuturesPaper::account`.

mod summary;
mod terms;

use super::{
    Fill, HistoryEvent, Order, Result,
    client::FuturesPaper,
    market::MarketFeed,
    types::{Leverage, OrderId, Perpetual},
};
pub use summary::{Balance, Freshness, PositionView, Positions, Status};
pub use terms::{AccountTerms, TermsUpdate};

#[derive(Debug)]
pub struct AccountNamespace<'a, F> {
    paper: &'a FuturesPaper<F>,
}

impl<'a, F> AccountNamespace<'a, F> {
    pub(crate) fn new(paper: &'a FuturesPaper<F>) -> Self {
        Self { paper }
    }
}

// These reconcile first. A symbol the venue cannot price is named in
// `unpriced_symbols` instead, so only the state file can fail them.
impl<F: MarketFeed> AccountNamespace<'_, F> {
    pub async fn balance(&self) -> Result<Balance> {
        let (session, marks) = self.paper.reconciled().await?;
        Ok(Balance::priced(&session.account, &marks))
    }

    pub async fn status(&self) -> Result<Status> {
        let (session, marks) = self.paper.reconciled().await?;
        Ok(Status::priced(&session.account, &marks))
    }

    pub async fn positions(&self) -> Result<Positions> {
        let (session, marks) = self.paper.reconciled().await?;
        Ok(Positions::priced(&session.account, &marks))
    }
}

// Reads of the stored state alone: no market, no save.
impl<F> AccountNamespace<'_, F> {
    pub fn open_orders(&self) -> Result<Vec<Order>> {
        Ok(self.paper.session()?.account.open_orders)
    }

    pub fn order(&self, id: &OrderId) -> Result<Order> {
        Ok(self.paper.session()?.account.open_order(id)?.clone())
    }

    pub fn fills(&self) -> Result<Vec<Fill>> {
        Ok(self.paper.session()?.account.fills)
    }

    pub fn history(&self) -> Result<Vec<HistoryEvent>> {
        Ok(self.paper.session()?.account.history)
    }

    /// Leverage preferences, or those whose symbol matches `filter`
    /// case-insensitively.
    pub fn leverage(&self, filter: Option<&str>) -> Result<Vec<(Perpetual, Leverage)>> {
        Ok(self
            .paper
            .session()?
            .account
            .leverage_preferences
            .into_iter()
            .filter(|(symbol, _)| filter.is_none_or(|f| symbol.matches(f)))
            .collect())
    }
}
