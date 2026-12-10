//! Each market reply's table, read from its typed fields.

use crate::output::{OwnTable, Table, json_cell};
use kraken_rest::futures::market::{
    FeeSchedules, Orderbook, SingleTicker, Ticker, Tickers, TradeHistory,
};

const TICKER_HEADERS: [&str; 5] = ["Symbol", "Last", "Bid", "Ask", "Vol24h"];

impl OwnTable for Tickers {
    fn table(&self) -> Table {
        Table::records(
            TICKER_HEADERS,
            self.tickers.iter().map(ticker_row).collect(),
        )
    }
}

impl OwnTable for SingleTicker {
    fn table(&self) -> Table {
        Table::records(TICKER_HEADERS, vec![ticker_row(&self.ticker)])
    }
}

/// An index has only a last value.
fn ticker_row(ticker: &Ticker) -> Vec<String> {
    match ticker {
        Ticker::Market(ticker) => vec![
            ticker.symbol.clone(),
            json_cell(&ticker.last),
            json_cell(&ticker.bid),
            json_cell(&ticker.ask),
            json_cell(&ticker.vol24h),
        ],
        Ticker::Index(index) => vec![
            index.symbol.clone(),
            json_cell(&index.last),
            "-".into(),
            "-".into(),
            "-".into(),
        ],
    }
}

/// Asks, then bids, every level.
impl OwnTable for Orderbook {
    fn table(&self) -> Table {
        let book = &self.order_book;
        let rows = [("Ask", &book.asks), ("Bid", &book.bids)]
            .into_iter()
            .flat_map(|(side, levels)| {
                levels.iter().map(move |level| {
                    vec![
                        side.to_string(),
                        json_cell(&level.price),
                        json_cell(&level.size),
                    ]
                })
            })
            .collect();
        Table::records(["OrderSide", "Price", "Size"], rows)
    }
}

impl OwnTable for TradeHistory {
    fn table(&self) -> Table {
        let rows = self
            .history
            .iter()
            .map(|trade| {
                vec![
                    json_cell(&trade.trade_id),
                    trade.time.clone(),
                    json_cell(&trade.side),
                    json_cell(&trade.price),
                    json_cell(&trade.size),
                    json_cell(&trade.kind),
                ]
            })
            .collect();
        Table::records(["trade_id", "time", "side", "price", "size", "type"], rows)
    }
}

impl OwnTable for FeeSchedules {
    fn table(&self) -> Table {
        let rows = self
            .fee_schedules
            .iter()
            .map(|schedule| vec![schedule.name.clone(), schedule.uid.clone()])
            .collect();
        Table::records(["Name", "Uid"], rows)
    }
}
