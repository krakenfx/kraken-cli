//! [`SpotPaper`], the spot account's one entry point: `trade()` changes the
//! account, `account()` reads it, and every verb is one transaction under the
//! journal's writer lock. A failed verb's audit,
//! [`Journal::record_failure`], is a second, best-effort transaction.

use super::{
    AccountEvent, CommandEntry, CommandOutcome, Error, FillSource, OrderRejection, PaperOrder,
    PaperOrderType, PaperState, PaperTrade, SpotError, Valuation,
    account::{Origin, PaperAccount},
    quotes::SpotQuotes,
};
use crate::{OrderId, OrderSide, Pnl};
use chrono::Utc;
use kraken_types::VenuePair;
use rust_decimal::Decimal;
use std::{fmt, path::PathBuf};

/// Where an account's event log lives, and who is writing to it.
#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
    origin: Origin,
}

impl Journal {
    pub fn new(path: PathBuf, origin: Origin) -> Self {
        Self { path, origin }
    }

    /// The account, under the log's writer lock until the handle drops.
    fn open(&self) -> Result<PaperAccount, SpotError> {
        PaperAccount::open_at(self.path.clone(), self.origin)
    }

    /// Leave a failed command on the audit trail: the command, and for an
    /// order its rejection. `category` is the host's name for the failure,
    /// stored as given. Best-effort, so it never shadows the failure itself:
    /// it takes the writer lock anew, and a journal it cannot open drops the
    /// audit.
    pub fn record_failure(&self, mut entry: CommandEntry, category: impl fmt::Display) {
        let mut account = match self.open() {
            Ok(account) => account,
            Err(err) => {
                // Not a warning: this open almost always fails as the command's
                // own did, and the caller already reports that failure.
                tracing::debug!(%err, command = %entry.name, "failed command not audited");
                return;
            }
        };
        let category = category.to_string();
        let mut events = Vec::with_capacity(2);
        if let Some(rejection) = rejection_of(&entry, &category) {
            events.push(AccountEvent::OrderRejected(rejection));
        }
        entry.outcome = CommandOutcome::Err { category };
        events.push(AccountEvent::Command(entry));
        account.audit(&account.stamp(events));
    }
}

/// How an order prices: at the touch now, or at its own limit once the book
/// reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderKind {
    Market,
    Limit { price: Decimal },
}

/// One order, in the engine's vocabulary.
#[derive(Debug, Clone)]
pub struct OrderRequest {
    pub side: OrderSide,
    pub pair: VenuePair,
    pub volume: Decimal,
    pub kind: OrderKind,
}

/// What one placed order became: a resting limit, or a fill.
#[derive(Debug, Clone)]
pub enum Placement {
    Limit { order: PaperOrder },
    Filled { trade: PaperTrade },
}

impl Placement {
    /// The type the order was placed as: a limit the book already crossed
    /// fills at once and stays a limit.
    pub fn order_type(&self) -> PaperOrderType {
        match self {
            Self::Limit { order } => order.order_type,
            // A placement fill untyped on its trade was a market order.
            Self::Filled { trade } => trade.order_type.unwrap_or(PaperOrderType::Market),
        }
    }

    fn event(&self) -> AccountEvent {
        match self {
            Self::Limit { order } => AccountEvent::OrderSubmitted {
                order: order.clone(),
            },
            Self::Filled { trade } => AccountEvent::OrderFilled {
                trade: trade.clone(),
            },
        }
    }

    fn outcome(&self) -> CommandOutcome {
        let (order_ids, trade_ids) = match self {
            Self::Limit { order } => (vec![order.id.clone()], Vec::new()),
            Self::Filled { trade } => (vec![trade.order_id.clone()], vec![trade.id.clone()]),
        };
        CommandOutcome::Ok {
            order_ids,
            trade_ids,
        }
    }
}

/// The realised side of a ledger: fills, and orders pulled before filling.
#[derive(Debug, Clone)]
pub struct History {
    pub trades: Vec<PaperTrade>,
    pub cancelled: Vec<PaperOrder>,
}

/// A ledger valued at the quotes, with the P&L measured from its start.
#[derive(Debug, Clone)]
pub struct Status {
    pub state: PaperState,
    pub valuation: Valuation,
    pub pnl: Pnl,
}

pub struct SpotPaper<Q> {
    journal: Journal,
    quotes: Q,
}

impl<Q: SpotQuotes> SpotPaper<Q> {
    pub fn new(journal: Journal, quotes: Q) -> Self {
        Self { journal, quotes }
    }

    pub fn trade(&self) -> TradeNamespace<'_, Q> {
        TradeNamespace { paper: self }
    }

    pub fn account(&self) -> AccountNamespace<'_, Q> {
        AccountNamespace { paper: self }
    }

    /// The order `request` would place against `state`, decided now.
    async fn decide(
        &self,
        state: &PaperState,
        request: &OrderRequest,
    ) -> Result<Placement, Error<Q::Error>> {
        state.simulation_fees()?;
        let OrderRequest {
            side, pair, volume, ..
        } = request;
        let at = Utc::now();
        Ok(match request.kind {
            OrderKind::Limit { price } => {
                // Refused here first, so a short balance never costs a quote.
                let order = state.decide_limit_order(*side, pair, *volume, price, at)?;
                let crossing = match self.quotes.quote(pair).await {
                    Ok(quote) => {
                        state.decide_crossing_limit(*side, pair, *volume, price, quote, at)?
                    }
                    // As a settle does: an offline venue rests the order
                    // rather than failing it.
                    Err(err) => {
                        tracing::warn!(%err, pair = pair.venue(), "no quote to match the limit order; it rests");
                        None
                    }
                };
                crossing.map_or(Placement::Limit { order }, |trade| Placement::Filled {
                    trade,
                })
            }
            OrderKind::Market => {
                let quote = self.quotes.quote(pair).await.map_err(Error::Venue)?;
                Placement::Filled {
                    trade: state.decide_market_order(*side, pair, *volume, quote, at)?,
                }
            }
        })
    }

    /// The account under its lock, its resting orders settled first.
    async fn settled(&self) -> Result<PaperAccount, Error<Q::Error>> {
        let mut account = self.journal.open()?;
        self.quotes
            .settle(&mut account)
            .await
            .map_err(Error::Venue)?;
        Ok(account)
    }
}

/// Cancels `orders` in one durable batch, audited under `entry`.
fn commit_cancels(
    account: &mut PaperAccount,
    orders: &[PaperOrder],
    mut entry: CommandEntry,
) -> Result<(), SpotError> {
    entry.outcome = CommandOutcome::Ok {
        order_ids: orders.iter().map(|o| o.id.clone()).collect(),
        trade_ids: Vec::new(),
    };
    let events = orders
        .iter()
        .map(|order| AccountEvent::OrderCancelled {
            order: order.clone(),
        })
        .collect();
    account.commit(events, entry)
}

/// The rejection an order command leaves; `None` for any other command.
fn rejection_of(entry: &CommandEntry, category: &str) -> Option<OrderRejection> {
    Some(OrderRejection {
        side: entry.side?,
        pair: entry.pair.clone()?,
        volume: entry.volume?,
        price: entry.price,
        category: category.to_owned(),
    })
}

pub struct TradeNamespace<'a, Q> {
    paper: &'a SpotPaper<Q>,
}

impl<Q: SpotQuotes> TradeNamespace<'_, Q> {
    /// A market order, or a limit the quote already crosses, fills on the
    /// spot; any other limit rests until a later settle crosses it.
    pub async fn place(
        &self,
        mut entry: CommandEntry,
        request: &OrderRequest,
    ) -> Result<Placement, Error<Q::Error>> {
        let mut account = self.paper.settled().await?;
        let placement = self.paper.decide(account.state()?, request).await?;
        entry.outcome = placement.outcome();
        account.commit(vec![placement.event()], entry)?;
        Ok(placement)
    }

    /// [`place`](Self::place)'s decision, committing nothing and settling
    /// nothing first, so the two can disagree.
    pub async fn validate(&self, request: &OrderRequest) -> Result<(), Error<Q::Error>> {
        let state = self.paper.journal.open()?.into_state()?;
        self.paper.quotes.catch_up().await.map_err(Error::Venue)?;
        self.paper.decide(&state, request).await?;
        Ok(())
    }

    pub async fn cancel(
        &self,
        entry: CommandEntry,
        id: &OrderId,
    ) -> Result<PaperOrder, Error<Q::Error>> {
        let mut account = self.paper.settled().await?;
        let order = account.state()?.decide_cancel(id)?;
        commit_cancels(&mut account, std::slice::from_ref(&order), entry)?;
        Ok(order)
    }

    /// Every resting order, cancelled in one durable batch.
    pub async fn cancel_all(
        &self,
        entry: CommandEntry,
    ) -> Result<Vec<PaperOrder>, Error<Q::Error>> {
        let mut account = self.paper.settled().await?;
        let cancelled = account.state()?.open_orders().to_vec();
        commit_cancels(&mut account, &cancelled, entry)?;
        Ok(cancelled)
    }
}

pub struct AccountNamespace<'a, Q> {
    paper: &'a SpotPaper<Q>,
}

impl<Q: SpotQuotes> AccountNamespace<'_, Q> {
    /// The orders still resting after a settle.
    pub async fn orders(
        &self,
        entry: CommandEntry,
        source: FillSource,
    ) -> Result<Vec<PaperOrder>, Error<Q::Error>> {
        Ok(self.read(entry, source).await?.into_open_orders())
    }

    pub async fn history(
        &self,
        entry: CommandEntry,
        source: FillSource,
    ) -> Result<History, Error<Q::Error>> {
        Ok(self.read(entry, source).await?.into())
    }

    pub async fn status(
        &self,
        entry: CommandEntry,
        source: FillSource,
    ) -> Result<Status, Error<Q::Error>> {
        let state = self.read(entry, source).await?;
        let valuation = self.paper.quotes.value(&state).await;
        let pnl = Pnl::between(state.starting_balance(), valuation.value);
        Ok(Status {
            state,
            valuation,
            pnl,
        })
    }

    /// The ledger after a settle, with the read left on the audit trail.
    /// `FillSource::Venue` skips the settle: a live ledger's fills arrive by
    /// transaction id from the venue, so the simulator never layers one on.
    async fn read(
        &self,
        mut entry: CommandEntry,
        source: FillSource,
    ) -> Result<PaperState, Error<Q::Error>> {
        let mut account = match source {
            FillSource::Simulated => self.paper.settled().await?,
            FillSource::Venue => self.paper.journal.open()?,
        };
        // Observation never fails the command it observes: `audit` swallows.
        entry.balances = Some(account.state()?.balances().clone());
        account.audit(&account.stamp(vec![AccountEvent::Command(entry)]));
        Ok(account.into_state()?)
    }
}
