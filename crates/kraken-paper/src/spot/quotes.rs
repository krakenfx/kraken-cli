//! The prices a spot paper account is decided and valued against, and the one
//! port a host supplies them through.

use super::{BALANCE_DUST, Error, PaperState, SpotError, Valuation, account::PaperAccount};
use crate::Quote;
use chrono::Utc;
use kraken_types::{Symbol, VenuePair};
use rust_decimal::Decimal;
use std::{collections::HashMap, future::Future};

/// Quotes by the canonical symbol they price, however the caller spelled it.
pub type Quotes = HashMap<Symbol, Quote>;

/// Where a paper account's prices come from: the crate's one seam to the
/// outside. A host implements [`quote`](Self::quote) over its client; the
/// crate's own policy covers the rest. A recorded tape overrides
/// [`settle`](Self::settle) and [`value`](Self::value), since its marks come
/// from folding the tape, not from asking.
pub trait SpotQuotes: Send + Sync {
    /// Reaches the caller unchanged inside [`crate::Error::Venue`].
    type Error: std::error::Error + Send + Sync + 'static;

    /// One pair, asked for in the caller's own spelling.
    fn quote(&self, pair: &VenuePair) -> impl Future<Output = Result<Quote, Self::Error>> + Send;

    /// Every pair, or an error when any is missing; keyed by each pair's
    /// symbol. A venue with a batch endpoint overrides the one-by-one default.
    fn quotes(
        &self,
        pairs: &[VenuePair],
    ) -> impl Future<Output = Result<Quotes, Self::Error>> + Send {
        async move {
            let mut quotes = Quotes::new();
            for pair in pairs {
                quotes.insert(pair.symbol().clone(), self.quote(pair).await?);
            }
            Ok(quotes)
        }
    }

    /// Fill the resting orders the current quotes cross, before a command
    /// reads or changes them. Best-effort: an offline machine must not fail a
    /// read, so a failed sync is logged and the orders stay open.
    fn settle(
        &self,
        account: &mut PaperAccount,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        async move {
            if let Err(err) = settle_at_quotes(self, account).await {
                tracing::warn!(%err, "could not sync pending orders");
            }
            Ok(())
        }
    }

    /// Bring the quotes up to now without filling or persisting anything: what
    /// a dry run calls in place of [`settle`](Self::settle). Asked quotes are
    /// always current; a tape's marks exist only once folded.
    fn catch_up(&self) -> impl Future<Output = Result<(), Self::Error>> + Send {
        async { Ok(()) }
    }

    /// The ledger's value in its starting currency, marked at the bid. What
    /// cannot be marked is reported unmarked, never valued at zero.
    fn value(&self, state: &PaperState) -> impl Future<Output = Valuation> + Send {
        value_at_quotes(self, state)
    }
}

async fn settle_at_quotes<Q: SpotQuotes + ?Sized>(
    quotes: &Q,
    account: &mut PaperAccount,
) -> Result<(), Error<Q::Error>> {
    // The venue is asked in each order's spelling; the engine prices an order
    // by its booked legs, which a mis-split spelling (`XRPRLUSD`) never is.
    let mut pairs: Vec<VenuePair> = Vec::new();
    let mut legs = Vec::new();
    for order in account.resting_orders() {
        let pair: VenuePair = order.pair.parse().map_err(SpotError::from)?;
        match order.symbol() {
            Ok(symbol) => legs.push((symbol, pair.symbol().clone())),
            Err(err) => tracing::warn!(order = %order.id, %err, "order legs unreadable; left open"),
        }
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    if pairs.is_empty() {
        return Ok(());
    }
    let asked = quotes.quotes(&pairs).await.map_err(Error::Venue)?;
    let by_legs: Quotes = legs
        .into_iter()
        .filter_map(|(symbol, asked_as)| Some((symbol, *asked.get(&asked_as)?)))
        .collect();
    let filled = account.settle(&by_legs, Utc::now())?;
    if filled > 0 {
        tracing::debug!(filled, "limit orders filled");
    }
    Ok(())
}

async fn value_at_quotes<Q: SpotQuotes + ?Sized>(quotes: &Q, state: &PaperState) -> Valuation {
    let currency = state.starting_currency();
    let held: Vec<&str> = state
        .balances()
        .iter()
        .filter(|&(asset, &amount)| asset != currency && amount > BALANCE_DUST)
        .map(|(asset, _)| asset.as_str())
        .collect();
    if held.is_empty() {
        return Valuation {
            value: state.balance(currency),
            ..Valuation::default()
        };
    }
    // `asset/currency` reads unambiguously where `{asset}{currency}` may not.
    let markets: Vec<VenuePair> = held
        .iter()
        .filter_map(|asset| format!("{asset}/{currency}").parse().ok())
        .collect();
    let marks = match quotes.quotes(&markets).await {
        Ok(marks) => marks,
        Err(err) => {
            // One unlisted pair errors the whole batch, so mark asset by asset
            // rather than blanking the valuation. Concurrently: these are
            // public reads, and a serial pass costs two round-trips per asset.
            tracing::debug!(%err, "batch valuation failed; marking asset by asset");
            futures_util::future::join_all(held.iter().map(|&asset| async move {
                let market: VenuePair = format!("{asset}/{currency}").parse().ok()?;
                let mark = resolve_mark(quotes, asset, currency).await?;
                Some((market.symbol().clone(), mark))
            }))
            .await
            .into_iter()
            .flatten()
            .collect()
        }
    };
    state.valuation(&marks)
}

/// The mark for `asset` in `quote`, from whichever way round the venue lists
/// the market.
///
/// A workspace denominated in BTC holds USD as soon as it sells, and Kraken
/// lists XBTUSD, not USDXBT. Without inverting the quoted pair that USD stays
/// unmarked and the workspace reports P&L on its BTC leg alone.
async fn resolve_mark<Q: SpotQuotes + ?Sized>(
    quotes: &Q,
    asset: &str,
    quote: &str,
) -> Option<Quote> {
    let direct: VenuePair = format!("{asset}/{quote}").parse().ok()?;
    if let Ok(found) = quotes.quote(&direct).await {
        return Some(found);
    }
    let listed: VenuePair = format!("{quote}/{asset}").parse().ok()?;
    let found = quotes.quote(&listed).await.ok()?;
    // Turning `asset` into `quote` means buying `quote` on that market, which
    // fills at its ask, so the conservative mark for the holding is 1/ask.
    Some(Quote {
        ask: invert(found.bid)?,
        bid: invert(found.ask)?,
    })
}

fn invert(price: Decimal) -> Option<Decimal> {
    Decimal::ONE
        .checked_div(price)
        .filter(|_| price > Decimal::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    /// The mark for a holding is what selling it would fetch, so inverting a
    /// market quoted the other way round has to cross the spread the same
    /// direction: the holding's bid comes from the quoted pair's ask.
    #[test]
    fn an_inverted_mark_crosses_the_spread_the_same_way() {
        let (ask, bid) = (dec!(64100), dec!(64000));
        let inverted_bid = invert(ask).unwrap();
        let inverted_ask = invert(bid).unwrap();
        assert!(
            inverted_bid < inverted_ask,
            "the inverted bid must stay below the inverted ask: {inverted_bid} / {inverted_ask}"
        );
        // 1 USD marked in BTC against a 64100 ask.
        assert_eq!(inverted_bid, dec!(1) / dec!(64100));
    }

    /// A zero or negative quote has no reciprocal; it must be reported unmarked
    /// rather than valued at infinity.
    #[test]
    fn a_nonpositive_quote_has_no_inverse() {
        assert!(invert(dec!(0)).is_none());
        assert!(invert(dec!(-5)).is_none());
    }
}
