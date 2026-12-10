//! Locate an order's individual fills without paging through unrelated trades.

use super::{FillWindow, ReceiptReader};
use crate::errors::{KrakenError, Result};
use kraken_rest::{Id, spot::account as rest};
use kraken_types::TxId;
use std::collections::{HashMap, HashSet};

pub(super) const QUERY_TRADES_CAP: usize = 20;

impl ReceiptReader<'_> {
    pub(super) async fn order_fill_windows(
        &mut self,
        orders: &HashSet<TxId>,
    ) -> Result<Vec<FillWindow>> {
        let ids: Vec<_> = orders
            .iter()
            .map(|order| Id::from(order.as_str()))
            .collect();
        let mut owners = HashMap::new();
        let mut filled_orders = 0;
        for batch in ids.chunks(super::super::QUERY_ORDERS_CAP) {
            let reply = self
                .read(&rest::QueryOrdersQuery {
                    txid: batch.to_vec().into(),
                    trades: true,
                    consolidate_taker: Some(false),
                    ..Default::default()
                })
                .await?;
            if let Some(missing) = batch.iter().find(|id| reply.get(id).is_none()) {
                return Err(KrakenError::Parse(format!(
                    "QueryOrders omitted requested order {missing}"
                )));
            }
            for (id, order) in reply {
                let trades = order.trades.unwrap_or_default();
                if trades.is_empty() && !order.volume_executed.is_zero() {
                    return Err(KrakenError::Parse(format!(
                        "executed order {id} has no fill IDs"
                    )));
                }
                filled_orders += usize::from(!trades.is_empty());
                owners.extend(trades.into_iter().map(|trade| (trade, id.clone())));
            }
        }
        self.set_filled_order_count(filled_orders);
        let ids: Vec<_> = owners.keys().cloned().collect();
        let mut times = Vec::with_capacity(ids.len());
        for batch in ids.chunks(QUERY_TRADES_CAP) {
            let reply = self
                .read(&rest::QueryTradesQuery {
                    txid: batch.to_vec().into(),
                    ..Default::default()
                })
                .await?;
            for id in batch {
                let fill = reply
                    .get(id)
                    .ok_or_else(|| KrakenError::Parse(format!("QueryTrades omitted fill {id}")))?;
                if owners.get(id) != Some(&fill.ordertxid) {
                    return Err(KrakenError::Parse(format!("order mismatch for fill {id}")));
                }
                let time = fill
                    .time
                    .to_utc()
                    .ok_or_else(|| KrakenError::Parse(format!("invalid time for fill {id}")))?;
                times.push((time.timestamp(), id.clone()));
            }
        }
        Ok(indexed_windows(times))
    }
}

// QueryTrades omits the ledger links. Read linked history around the known
// execution instants, merging overlapping windows even across multiple orders.
fn indexed_windows(mut times: Vec<(i64, Id<rest::Fill>)>) -> Vec<FillWindow> {
    times.sort_unstable_by_key(|(time, _)| *time);
    let mut windows: Vec<FillWindow> = Vec::new();
    for (time, id) in times {
        if let Some(window) = windows.last_mut().filter(|w| time - 1 <= w.end) {
            window.end = time + 1;
            window.ids.get_or_insert_default().insert(id);
        } else {
            windows.push(FillWindow {
                start: time - 1,
                end: time + 1,
                ids: Some(HashSet::from([id])),
                as_of: None,
            });
        }
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearby_fills_share_one_read_and_distant_fills_do_not_scan_the_gap() {
        let result = indexed_windows(vec![
            (10000, Id::from("C")),
            (102, Id::from("B")),
            (100, Id::from("A")),
        ]);
        assert_eq!(result.len(), 2);
        assert_eq!((result[0].start, result[0].end), (99, 103));
        assert_eq!(result[0].ids.as_ref().unwrap().len(), 2);
        assert_eq!((result[1].start, result[1].end), (9999, 10001));
    }
}
