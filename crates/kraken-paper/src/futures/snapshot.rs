//! Reading the market through the feed, best-effort where the engine allows.

use super::{
    Error, FuturesError,
    engine::MarginAccount,
    market::{Market, MarketFeed, Marks, OrderBook},
    types::Perpetual,
};
use rust_decimal::Decimal;
use std::collections::BTreeSet;

/// Prices every symbol the account holds or rests orders on; `None` when
/// there is nothing to price. A symbol whose ticker fails is named unpriced
/// rather than failing the call, so one delisted perpetual cannot lock every
/// command; its funding waits for a priced pass.
pub(crate) async fn marks<F: MarketFeed>(feed: &F, account: &MarginAccount) -> Option<Marks> {
    let held: BTreeSet<&Perpetual> = account.positions.iter().map(|p| &p.symbol).collect();
    let symbols: BTreeSet<&Perpetual> = account
        .open_orders
        .iter()
        .map(|o| &o.symbol)
        .chain(held.iter().copied())
        .collect();
    if symbols.is_empty() {
        return None;
    }

    let mut marks = Marks::default();
    for &symbol in &symbols {
        let ticker = match feed.ticker(symbol).await {
            Ok(ticker) if ticker.is_priced() => ticker,
            Ok(_) => {
                tracing::warn!(%symbol, "ticker has no positive price; symbol left unpriced");
                marks.unpriced.insert(symbol.clone());
                continue;
            }
            Err(error) => {
                tracing::warn!(%symbol, %error, "no ticker; symbol left unpriced");
                marks.unpriced.insert(symbol.clone());
                continue;
            }
        };
        for (prices, price) in [
            (&mut marks.mark, Some(ticker.mark)),
            (&mut marks.last, ticker.last),
            (&mut marks.index, Some(ticker.index)),
        ] {
            if let Some(price) = price.filter(|&p| p > Decimal::ZERO) {
                prices.insert(symbol.clone(), price);
            }
        }
    }
    for &symbol in held.iter().filter(|s| !marks.unpriced.contains(**s)) {
        match feed.funding_rate(symbol).await {
            Ok(rate) => {
                marks.funding.insert(symbol.clone(), rate);
            }
            // Funding accrues from the last charge, so a later pass catches up.
            Err(error) => tracing::warn!(%symbol, %error, "no funding rate; funding deferred"),
        }
    }
    Some(marks)
}

/// The ticker must answer with a price; a missing book falls back to the
/// touch.
pub(crate) async fn quote<F: MarketFeed>(
    feed: &F,
    symbol: &Perpetual,
) -> Result<Market, Error<F::Error>> {
    let ticker = feed.ticker(symbol).await.map_err(Error::Venue)?;
    if !ticker.is_priced() {
        return Err(FuturesError::UnpricedQuote(symbol.clone()).into());
    }
    let book = feed.order_book(symbol).await.unwrap_or_else(|error| {
        tracing::debug!(%symbol, %error, "order book unavailable");
        OrderBook::default()
    });
    Ok(Market {
        ticker,
        book: book.best_first(),
    })
}
