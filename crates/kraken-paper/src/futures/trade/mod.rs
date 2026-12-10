//! `TradeNamespace`: placing, amending and cancelling paper orders. Reached
//! through `FuturesPaper::trade`.

mod requests;
mod types;

use super::{
    Error, Order, Result,
    client::FuturesPaper,
    market::MarketFeed,
    snapshot,
    types::{Leverage, Perpetual},
};
pub use requests::{CancelRequest, OrderAmendRequest, OrderRequest};
use std::collections::{BTreeSet, HashMap};
pub use types::{
    BatchOrderResult, BatchOutcome, DeviationUnit, OrderPlacement, OrderType, PriceField,
    TriggerSignal,
};

#[derive(Debug)]
pub struct TradeNamespace<'a, F> {
    paper: &'a FuturesPaper<F>,
}

impl<'a, F> TradeNamespace<'a, F> {
    pub(crate) fn new(paper: &'a FuturesPaper<F>) -> Self {
        Self { paper }
    }
}

impl<F: MarketFeed> TradeNamespace<'_, F> {
    /// Reconciles, then places the order against a fresh quote, its margin
    /// checked at the marks the reconcile priced the account at.
    pub async fn order(
        &self,
        req: OrderRequest,
    ) -> std::result::Result<OrderPlacement, Error<F::Error>> {
        self.paper.ensure_listed([&req.symbol]).await?;
        let (mut session, marks) = self.paper.reconciled().await?;
        let quote = snapshot::quote(self.paper.feed(), &req.symbol).await?;
        let placed = session.account.place_order(req, &quote, &marks)?;
        session.save()?;
        Ok(placed)
    }

    /// Places the rows in order. A row the engine refuses, or whose symbol
    /// the venue gave no quote for, fails alone.
    pub async fn order_batch(
        &self,
        batch: Vec<OrderRequest>,
    ) -> std::result::Result<Vec<BatchOrderResult>, Error<F::Error>> {
        self.paper
            .ensure_listed(batch.iter().map(|req| &req.symbol))
            .await?;
        let (mut session, marks) = self.paper.reconciled().await?;
        let symbols: BTreeSet<&Perpetual> = batch.iter().map(|req| &req.symbol).collect();
        let mut quotes = HashMap::new();
        for symbol in symbols {
            if let Ok(quote) = snapshot::quote(self.paper.feed(), symbol).await {
                quotes.insert(symbol.clone(), quote);
            }
        }
        let results = session.account.place_batch(batch, &quotes, &marks);
        session.save()?;
        Ok(results)
    }

    /// Reconciles first, like an order: an amend that adds margin is checked
    /// at the same marks, and a post-only's new price against a fresh quote.
    pub async fn order_amend(
        &self,
        req: OrderAmendRequest,
    ) -> std::result::Result<Order, Error<F::Error>> {
        let (mut session, marks) = self.paper.reconciled().await?;
        let quote = match session.account.amend_quote_symbol(&req)? {
            Some(symbol) => Some(snapshot::quote(self.paper.feed(), &symbol).await?),
            None => None,
        };
        let amended = session.account.amend_order(req, quote.as_ref(), &marks)?;
        session.save()?;
        Ok(amended)
    }
}

impl<F> TradeNamespace<'_, F> {
    pub fn cancel(&self, req: &CancelRequest) -> Result<Order> {
        let mut session = self.paper.session()?;
        let cancelled = session.account.cancel_order(req)?;
        session.save()?;
        Ok(cancelled)
    }

    /// Every resting order, or those whose symbol matches `filter`
    /// case-insensitively.
    pub fn cancel_all(&self, filter: Option<&str>) -> Result<Vec<Order>> {
        let mut session = self.paper.session()?;
        let cancelled = session.account.cancel_all(filter);
        session.save()?;
        Ok(cancelled)
    }

    /// The leverage an order on `symbol` takes when it names none.
    pub fn set_leverage(&self, symbol: Perpetual, leverage: Leverage) -> Result<()> {
        let mut session = self.paper.session()?;
        session.account.set_leverage(symbol, leverage);
        session.save()
    }
}
