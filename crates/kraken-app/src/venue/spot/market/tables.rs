//! Each market reply's table, read from its typed fields.

use crate::output::{OwnTable, Table, json_cell};
use kraken_rest::spot::{
    iso_times::{IsoSpreads, IsoTrades},
    market::{
        AssetPairs, Assets, Depth, GroupedBook, Ohlc, ServerTime, Spread, Spreads, SystemStatus,
        Tickers, Trade, TradeOrderType, Trades,
    },
};
use kraken_types::time::IsoTimestamp;

/// `--all` returns about a thousand pairs.
const TABLE_PAIRS: usize = 50;
/// Levels a side; JSON carries the full requested depth.
const TABLE_LEVELS: usize = 10;
/// The newest trades; JSON carries the full page.
const TABLE_TRADES: usize = 20;
/// The newest spreads; JSON carries the full page.
const TABLE_SPREADS: usize = 20;

impl OwnTable for SystemStatus {
    fn table(&self) -> Table {
        Table::key_value([
            ("Status", json_cell(&self.status)),
            ("Timestamp", self.timestamp.clone()),
        ])
    }
}

impl OwnTable for ServerTime {
    fn table(&self) -> Table {
        Table::key_value([
            ("Unix Time", self.unixtime.to_string()),
            ("RFC 1123", self.rfc1123.clone()),
        ])
    }
}

impl OwnTable for GroupedBook {
    fn table(&self) -> Table {
        Table::see_json("Grouped orderbook")
    }
}

impl OwnTable for Assets {
    fn table(&self) -> Table {
        let mut assets: Vec<_> = self.iter().collect();
        assets.sort_by(|(a, _), (b, _)| a.cmp(b));
        let rows = assets
            .into_iter()
            .map(|(asset, info)| {
                vec![
                    asset.to_string(),
                    info.altname.clone(),
                    info.decimals.to_string(),
                    info.display_decimals.to_string(),
                    json_cell(&info.status),
                ]
            })
            .collect();
        Table::records(
            ["Asset", "Altname", "Decimals", "Display Decimals", "Status"],
            rows,
        )
    }
}

impl OwnTable for AssetPairs {
    fn table(&self) -> Table {
        let mut pairs: Vec<_> = self.published().collect();
        pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
        let rows = pairs
            .into_iter()
            .map(|(name, pair)| {
                vec![
                    name,
                    json_cell(&pair.status),
                    json_cell(&pair.tick_size),
                    json_cell(&pair.ordermin),
                    json_cell(&pair.costmin),
                ]
            })
            .collect();
        Table::records(
            ["Pair", "Status", "Tick Size", "Order Min", "Cost Min"],
            rows,
        )
    }
}

impl OwnTable for Tickers {
    fn table(&self) -> Table {
        let rows = self
            .iter()
            .take(TABLE_PAIRS)
            .map(|(pair, ticker)| {
                vec![
                    pair.clone(),
                    json_cell(&ticker.ask_price),
                    json_cell(&ticker.bid_price),
                    json_cell(&ticker.last_price),
                    json_cell(&ticker.volume_24h),
                    json_cell(&ticker.high_24h),
                    json_cell(&ticker.low_24h),
                ]
            })
            .collect();
        let mut table = Table::records(
            [
                "Pair",
                "Ask",
                "Bid",
                "Last",
                "Volume (24h)",
                "High (24h)",
                "Low (24h)",
            ],
            rows,
        );
        if self.len() > TABLE_PAIRS {
            table.footer = vec![format!(
                "{} more pairs omitted from the table; JSON output carries all",
                self.len() - TABLE_PAIRS
            )];
        }
        table
    }
}

impl OwnTable for Ohlc {
    fn table(&self) -> Table {
        let rows = self
            .candles
            .iter()
            .map(|candle| {
                vec![
                    candle.time.to_string(),
                    json_cell(&candle.open),
                    json_cell(&candle.high),
                    json_cell(&candle.low),
                    json_cell(&candle.close),
                    json_cell(&candle.volume),
                ]
            })
            .collect();
        Table::records(["Time", "Open", "High", "Low", "Close", "Volume"], rows)
    }
}

impl OwnTable for Depth {
    fn table(&self) -> Table {
        let rows = [("ASK", &self.asks), ("BID", &self.bids)]
            .into_iter()
            .flat_map(|(side, levels)| {
                levels.iter().take(TABLE_LEVELS).map(move |level| {
                    vec![
                        side.to_string(),
                        json_cell(&level.price),
                        json_cell(&level.volume),
                    ]
                })
            })
            .collect();
        Table::records(["Side", "Price", "Volume"], rows)
    }
}

impl OwnTable for Trades {
    fn table(&self) -> Table {
        trades_table(self.trades.iter().map(|trade| (trade, None)))
    }
}

impl OwnTable for IsoTrades<'_> {
    fn table(&self) -> Table {
        trades_table(
            self.trades
                .iter()
                .map(|trade| (trade.row, trade.time_iso.as_ref())),
        )
    }
}

/// Public trades arrive oldest first; the table shows the newest.
fn trades_table<'a>(
    trades: impl DoubleEndedIterator<Item = (&'a Trade, Option<&'a IsoTimestamp>)>,
) -> Table {
    let rows = trades
        .rev()
        .take(TABLE_TRADES)
        .map(|(trade, iso)| {
            vec![
                json_cell(&trade.price),
                json_cell(&trade.volume),
                iso.map_or_else(|| trade.time.to_string(), ToString::to_string),
                json_cell(&trade.side),
                match trade.order_type {
                    TradeOrderType::Limit => "limit",
                    TradeOrderType::Market => "market",
                }
                .to_string(),
            ]
        })
        .collect();
    Table::records(["Price", "Volume", "Time", "Side", "Type"], rows)
}

impl OwnTable for Spreads {
    fn table(&self) -> Table {
        spreads_table(self.spreads.iter().map(|spread| (spread, None)))
    }
}

impl OwnTable for IsoSpreads<'_> {
    fn table(&self) -> Table {
        spreads_table(
            self.spreads
                .iter()
                .map(|spread| (spread.row, spread.time_iso.as_ref())),
        )
    }
}

fn spreads_table<'a>(
    spreads: impl DoubleEndedIterator<Item = (&'a Spread, Option<&'a IsoTimestamp>)>,
) -> Table {
    let rows = spreads
        .rev()
        .take(TABLE_SPREADS)
        .map(|(spread, iso)| {
            vec![
                iso.map_or_else(|| spread.time.to_string(), ToString::to_string),
                json_cell(&spread.bid),
                json_cell(&spread.ask),
            ]
        })
        .collect();
    Table::records(["Time", "Bid", "Ask"], rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_rest::spot::market::Ticker;

    fn ticker_table(pairs: usize) -> Table {
        let ticker: Ticker = serde_json::from_value(serde_json::json!({
            "a": ["1", "1", "1"], "b": ["1", "1", "1"], "c": ["1", "1"], "v": ["1", "1"],
            "p": ["1", "1"], "t": [1, 1], "l": ["1", "1"], "h": ["1", "1"], "o": "1",
        }))
        .unwrap();
        let tickers: Tickers = (0..pairs)
            .map(|n| (format!("PAIR{n}"), ticker.clone()))
            .collect();
        tickers.table()
    }

    #[test]
    fn the_ticker_table_stops_at_its_cap() {
        let table = ticker_table(TABLE_PAIRS + 2);
        assert_eq!(table.rows.len(), TABLE_PAIRS);
        assert_eq!(
            table.footer,
            ["2 more pairs omitted from the table; JSON output carries all"]
        );
    }

    #[test]
    fn a_ticker_table_at_its_cap_has_no_footer() {
        let table = ticker_table(TABLE_PAIRS);
        assert_eq!(table.rows.len(), TABLE_PAIRS);
        assert!(table.footer.is_empty());
    }
}
