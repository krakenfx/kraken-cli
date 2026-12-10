//! `FuturesPaper`: the futures paper account behind one facade, shaped like
//! kraken-api-sdk's `Client` with its `trade()` and `account()` namespaces.

use super::{
    Error, FuturesError, Result,
    account::AccountNamespace,
    engine::MarginAccount,
    market::{MarketFeed, Marks},
    snapshot,
    store::StateFile,
    trade::TradeNamespace,
    types::Perpetual,
};
use kraken_recording::FileLock;

/// Every call holds the state lock for its whole read-modify-write, so
/// overlapping commands are refused rather than interleaved.
#[derive(Debug)]
pub struct FuturesPaper<F> {
    store: StateFile,
    feed: F,
}

/// One call's hold on the account: the state lock and the loaded state.
pub(crate) struct Session<'a> {
    store: &'a StateFile,
    _lock: FileLock,
    pub(crate) account: MarginAccount,
}

impl Session<'_> {
    pub(crate) fn save(&self) -> Result<()> {
        self.store.save(&self.account)
    }
}

impl<F> FuturesPaper<F> {
    pub fn new(store: StateFile, feed: F) -> Self {
        Self { store, feed }
    }

    pub fn trade(&self) -> TradeNamespace<'_, F> {
        TradeNamespace::new(self)
    }

    pub fn account(&self) -> AccountNamespace<'_, F> {
        AccountNamespace::new(self)
    }

    pub(crate) fn session(&self) -> Result<Session<'_>> {
        let lock = self.store.lock()?;
        Ok(Session {
            store: &self.store,
            _lock: lock,
            account: self.store.load()?,
        })
    }

    pub(crate) fn feed(&self) -> &F {
        &self.feed
    }
}

impl<F: MarketFeed> FuturesPaper<F> {
    /// A locked session, brought up to the market first, with what it priced
    /// the account at. The reconcile is saved even if the call goes on to
    /// fail: the fills it finds happened. A failed save only warns.
    pub(crate) async fn reconciled(&self) -> Result<(Session<'_>, Marks)> {
        let mut session = self.session()?;
        let Some(marks) = snapshot::marks(&self.feed, &session.account).await else {
            return Ok((session, Marks::default()));
        };
        session.account.reconcile(&marks);
        if let Err(error) = session.save() {
            tracing::warn!(%error, "could not save the reconciled futures paper state");
        }
        Ok((session, marks))
    }

    /// Refuses the first symbol the venue does not list.
    pub(crate) async fn ensure_listed<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a Perpetual>,
    ) -> std::result::Result<(), Error<F::Error>> {
        let listed = self.feed.perpetuals().await.map_err(Error::Venue)?;
        match symbols.into_iter().find(|symbol| !listed.contains(*symbol)) {
            Some(unlisted) => Err(FuturesError::NotListed(unlisted.clone()).into()),
            None => Ok(()),
        }
    }
}
