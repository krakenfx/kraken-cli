//! Futures public market data, no key needed. The paper engine's feed reads
//! the same replies through the same methods.

mod tables;

use crate::{
    errors::{KrakenError, Result},
    venue::rest_bridge,
};
use kraken_contract::futures as args;
use kraken_paper::futures::{
    market::{BookLevel, MarketFeed, OrderBook, Ticker},
    types::Perpetual,
};
use kraken_rest::futures::{
    FuturesRest, Reply,
    market::{
        self as rest, FeeSchedules, FundingRates, InstrumentStatus, InstrumentStatuses,
        Instruments, Orderbook, SingleTicker, Tickers, TradeHistory,
    },
};
use kraken_types::futures::Symbol;
use rust_decimal::Decimal;
use std::collections::BTreeSet;

pub(crate) struct Market(pub(super) FuturesRest);

impl Market {
    pub(crate) async fn instruments(&self) -> Result<Reply<Instruments>> {
        Ok(self.0.query(&rest::InstrumentsQuery {}).await?)
    }

    pub(crate) async fn tickers(&self) -> Result<Reply<Tickers>> {
        Ok(self.0.query(&rest::TickersQuery {}).await?)
    }

    pub(crate) async fn ticker(&self, symbol: impl Into<String>) -> Result<Reply<SingleTicker>> {
        let query = rest::TickerQuery {
            symbol: rest_bridge::segment("symbol", symbol.into())?,
        };
        Ok(self.0.query(&query).await?)
    }

    pub(crate) async fn orderbook(&self, symbol: impl Into<String>) -> Result<Reply<Orderbook>> {
        let query = rest::OrderbookQuery {
            symbol: rest_bridge::segment("symbol", symbol.into())?,
        };
        Ok(self.0.query(&query).await?)
    }

    /// The contract's recent public trades.
    pub(crate) async fn history(&self, args: args::History) -> Result<Reply<TradeHistory>> {
        let args::History {
            symbol,
            since,
            before,
        } = args;
        let query = rest::TradeHistoryQuery {
            symbol: rest_bridge::segment("symbol", symbol)?,
            since,
            before,
        };
        Ok(self.0.query(&query).await?)
    }

    pub(crate) async fn fee_schedules(&self) -> Result<Reply<FeeSchedules>> {
        Ok(self.0.query(&rest::FeeSchedulesQuery {}).await?)
    }

    pub(crate) async fn instrument_status(
        &self,
        symbol: impl Into<String>,
    ) -> Result<Reply<InstrumentStatus>> {
        let query = rest::InstrumentStatusQuery {
            symbol: rest_bridge::segment("symbol", symbol.into())?,
        };
        Ok(self.0.query(&query).await?)
    }

    pub(crate) async fn instrument_statuses(&self) -> Result<Reply<InstrumentStatuses>> {
        Ok(self.0.query(&rest::InstrumentStatusesQuery {}).await?)
    }

    pub(crate) async fn funding_rates(
        &self,
        symbol: impl Into<String>,
    ) -> Result<Reply<FundingRates>> {
        let query = rest::FundingRatesQuery {
            symbol: rest_bridge::segment("symbol", symbol.into())?,
        };
        Ok(self.0.query(&query).await?)
    }
}

/// The futures paper engine's market port: public reads only, as pricing a
/// paper account needs no credentials.
impl MarketFeed for Market {
    type Error = KrakenError;

    async fn perpetuals(&self) -> Result<BTreeSet<Perpetual>> {
        let instruments = self.instruments().await?;
        let mut perpetuals = BTreeSet::new();
        for instrument in instruments.body.instruments {
            match instrument.symbol.parse::<Symbol>().map(Perpetual::try_from) {
                Ok(Ok(perpetual)) => {
                    perpetuals.insert(perpetual);
                }
                // A fixed-date contract is listed, just not paper-tradable.
                Ok(Err(_)) => {}
                Err(error) => {
                    tracing::debug!(symbol = %instrument.symbol, %error, "not a futures contract")
                }
            }
        }
        Ok(perpetuals)
    }

    async fn ticker(&self, symbol: &Perpetual) -> Result<Ticker> {
        // The inherent `ticker`, which returns the venue's reply.
        let reply = Market::ticker(self, symbol.as_str()).await?;
        let rest::Ticker::Market(ticker) = reply.body.ticker else {
            return Err(KrakenError::Parse(format!(
                "{symbol} quotes an index, not a tradable contract"
            )));
        };
        Ok(Ticker {
            bid: ticker.bid,
            ask: ticker.ask,
            last: ticker.last,
            mark: ticker.mark_price,
            index: ticker.index_price,
        })
    }

    async fn order_book(&self, symbol: &Perpetual) -> Result<OrderBook> {
        let rest::Book { asks, bids } = self.orderbook(symbol.as_str()).await?.body.order_book;
        let levels = |side: Vec<rest::BookLevel>| {
            side.into_iter()
                .map(|level| BookLevel {
                    price: level.price,
                    size: level.size,
                })
                .collect()
        };
        Ok(OrderBook {
            asks: levels(asks),
            bids: levels(bids),
        })
    }

    async fn funding_rate(&self, symbol: &Perpetual) -> Result<Decimal> {
        self.funding_rates(symbol.as_str())
            .await?
            .body
            .rates
            .last()
            .map(|entry| entry.relative_funding_rate)
            .ok_or_else(|| KrakenError::Parse("No funding rate entries".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_paper::futures::{FuturesPaper, trade::OrderRequest};

    /// kraken-mcp boxes every command future as `Send`; this fails here, not
    /// there, when a facade call over the real feed stops being `Send`.
    #[expect(dead_code, reason = "a compile-time check; never called")]
    fn facade_futures_over_the_rest_feed_are_send(paper: &FuturesPaper<Market>, req: OrderRequest) {
        fn send<T: Send>(_: T) {}
        send(paper.trade().order(req.clone()));
        send(paper.trade().order_batch(vec![req]));
        send(paper.account().balance());
        send(paper.account().status());
        send(paper.account().positions());
    }
}
