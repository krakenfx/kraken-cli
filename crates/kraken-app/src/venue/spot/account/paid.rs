//! Joins each execution to the ledger entries Kraken identifies for that fill.

mod index;
mod reader;

use self::reader::ReceiptReader;
use super::Account;
use crate::errors::{KrakenError, Result};
use chrono::{DateTime, Utc};
use kraken_contract::account::PaidSelection;
use kraken_fees::{FeeDebit, FillFees, Liquidity, PaidFees};
use kraken_rest::{
    Id,
    spot::{AssetClass, account as rest},
};
use kraken_types::{AssetCode, TxId};
use std::collections::{HashMap, HashSet, VecDeque};

const HISTORY_PAGE_SIZE: usize = 50;

struct FillWindow {
    start: i64,
    end: i64,
    ids: Option<HashSet<Id<rest::Fill>>>,
    as_of: Option<DateTime<Utc>>,
}

impl FillWindow {
    fn through(start: i64, end: i64, now: DateTime<Utc>) -> Option<Self> {
        let as_of = (end > now.timestamp()).then_some(now);
        let end = end.min(now.timestamp() + i64::from(now.timestamp_subsec_nanos() != 0));
        (start < end).then_some(Self {
            start,
            end,
            ids: None,
            as_of,
        })
    }
}

impl Account {
    pub(crate) async fn fees_paid(
        &self,
        selection: PaidSelection,
    ) -> Result<PaidFees<TxId, AssetCode>> {
        let mut reader = ReceiptReader::new(self, (&selection).into());
        let (windows, orders) = match selection {
            PaidSelection::Orders(orders) => {
                let windows = reader.order_fill_windows(&orders).await?;
                reader.check_order_windows(&windows)?;
                (windows, orders)
            }
            PaidSelection::Window { start, end } => {
                let Some(window) = FillWindow::through(start, end, Utc::now()) else {
                    return Ok(PaidFees::default());
                };
                (vec![window], HashSet::new())
            }
        };
        let mut rows = Vec::new();
        for window in windows {
            rows.extend(reader.paid_window(window).await?);
        }
        PaidFees::from_fills(rows, orders).map_err(|error| KrakenError::Parse(error.to_string()))
    }
}

impl ReceiptReader<'_> {
    async fn paid_window(&mut self, window: FillWindow) -> Result<Vec<FillFees<TxId, AssetCode>>> {
        let FillWindow {
            start,
            end,
            mut ids,
            as_of,
        } = window;
        let mut query = rest::TradesHistoryQuery {
            ledgers: true,
            consolidate_taker: Some(false),
            window: rest::Window {
                start: Some(rest::Bound::Time(start)),
                end: Some(rest::Bound::Time(end)),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut fills = HashMap::new();
        loop {
            let page: rest::TradesHistory = self.read(&query).await?;
            let next = next_offset(&query.window, page.trades.len(), page.count)?;
            // The venue takes whole-second bounds. Pin later offsets to this
            // page's newest ID so new fills in the partial second cannot shift them.
            if as_of.is_some()
                && query.window.ofs.is_none()
                && let Some((id, _)) = page.trades.iter().next()
            {
                query.window.end = Some(rest::Bound::Id(id.to_string()));
            }
            for (id, fill) in page.trades {
                if let Some(cutoff) = as_of
                    && fill
                        .time
                        .to_utc()
                        .ok_or_else(|| KrakenError::Parse(format!("invalid time for fill {id}")))?
                        > cutoff
                {
                    continue;
                }
                if ids.as_mut().is_none_or(|wanted| wanted.remove(&id)) {
                    fills.insert(id, fill);
                }
            }
            if ids.as_ref().is_some_and(HashSet::is_empty) {
                break;
            }
            let Some(offset) = next else { break };
            // A time range needs every page. A lookup by ID can finish on any page.
            if ids.is_none() {
                let unseen = page.count.map(|count| count - offset);
                let trade_pages = unseen.map_or(1, |n| n.div_ceil(HISTORY_PAGE_SIZE as u64));
                let known_links = fills
                    .values()
                    .filter_map(|fill| fill.ledgers.as_ref())
                    .flatten()
                    .collect::<HashSet<_>>()
                    .len()
                    .max(fills.len()) as u64;
                // History is newest first. Once a fill qualifies, every older
                // fill also needs at least one distinct ledger debit.
                let ledger_rows = if as_of.is_none() || !fills.is_empty() {
                    known_links.saturating_add(unseen.unwrap_or_default())
                } else {
                    known_links
                };
                self.check_history_pages(
                    trade_pages,
                    ledger_rows.div_ceil(HISTORY_PAGE_SIZE as u64),
                )?;
            }
            query.window.ofs = Some(offset);
        }
        if let Some(id) = ids.iter().flatten().next() {
            return Err(KrakenError::Parse(format!(
                "linked history omitted fill {id}"
            )));
        }
        self.fill_roles(&mut fills).await?;
        let mut debits = self.fee_debits(&fills).await?;
        fills
            .into_iter()
            .map(|(id, fill)| {
                let missing =
                    || KrakenError::Parse(format!("fill {id} has incomplete ledger entries"));
                let ids = fill
                    .ledgers
                    .filter(|ids| !ids.is_empty())
                    .ok_or_else(missing)?;
                let debits = ids
                    .into_iter()
                    .map(|id| debits.remove(&id).ok_or_else(missing))
                    .collect::<Result<Vec<_>>>()?;
                let maker = fill.maker.ok_or_else(|| {
                    KrakenError::Parse(format!("fill {id} has no maker/taker role"))
                })?;
                Ok(FillFees {
                    order: TxId::from(fill.ordertxid.to_string()),
                    pair: fill.pair.to_string(),
                    volume: fill
                        .vol
                        .try_into()
                        .map_err(|err| KrakenError::Parse(format!("fill {id}: {err}")))?,
                    role: if maker {
                        Liquidity::Maker
                    } else {
                        Liquidity::Taker
                    },
                    debits,
                })
            })
            .collect()
    }

    async fn fill_roles(&mut self, fills: &mut HashMap<Id<rest::Fill>, rest::Fill>) -> Result<()> {
        let missing: Vec<_> = fills
            .iter()
            .filter(|(_, fill)| fill.maker.is_none())
            .map(|(id, _)| id.clone())
            .collect();
        // QueryTrades takes fill IDs, twenty at a time. Most history pages already
        // include the role.
        for batch in missing.chunks(index::QUERY_TRADES_CAP) {
            let page = self
                .read(&rest::QueryTradesQuery {
                    txid: batch.to_vec().into(),
                    ..Default::default()
                })
                .await?;
            for (id, found) in page {
                if let Some(fill) = fills.get_mut(&id) {
                    fill.maker = found.maker;
                }
            }
        }
        Ok(())
    }

    async fn fee_debits(
        &mut self,
        fills: &HashMap<Id<rest::Fill>, rest::Fill>,
    ) -> Result<HashMap<String, FeeDebit<AssetCode>>> {
        let mut wanted = HashSet::new();
        let mut first = i64::MAX;
        let mut last = i64::MIN;
        for (id, fill) in fills {
            let at = fill
                .time
                .to_utc()
                .ok_or_else(|| KrakenError::Parse(format!("invalid time for fill {id}")))?
                .timestamp();
            first = first.min(at);
            last = last.max(at);
            let ids = fill
                .ledgers
                .as_ref()
                .filter(|ids| !ids.is_empty())
                .ok_or_else(|| KrakenError::Parse(format!("fill {id} has no ledger links")))?;
            wanted.extend(ids.iter().map(String::as_str));
        }
        let mut debits = HashMap::new();
        if wanted.is_empty() {
            return Ok(debits);
        }
        let mixed_classes = fills.values().any(|fill| match &fill.aclass {
            Some(class) => *class == AssetClass::TokenizedAsset,
            None => kraken_types::is_tokenized_key(fill.pair.as_str()),
        });
        // The API's start is exclusive and its bounds have only whole seconds.
        let mut queries = VecDeque::from([None, Some(AssetClass::TokenizedAsset)].map(|aclass| {
            rest::LedgerQuery {
                aclass,
                window: rest::Window {
                    start: Some(rest::Bound::Time(first - 1)),
                    end: Some(rest::Bound::Time(last + 1)),
                    ..Default::default()
                },
                ..Default::default()
            }
        }));
        while let Some(mut query) = queries.pop_front() {
            self.check_history_pages(0, wanted.len().div_ceil(HISTORY_PAGE_SIZE) as u64)?;
            let page: rest::Ledger = self.read(&query).await?;
            let next = next_offset(&query.window, page.ledger.len(), page.count)?;
            for (id, row) in page.ledger {
                if wanted.remove(id.as_str()) {
                    debits.insert(
                        id.to_string(),
                        FeeDebit {
                            currency: AssetCode::from_wire(row.asset.as_str()),
                            amount: row.fee,
                        },
                    );
                }
            }
            if wanted.is_empty() {
                break;
            }
            if let Some(offset) = next {
                query.window.ofs = Some(offset);
                // Alternate independent class offsets for xStocks so unrelated
                // currency activity cannot exhaust the receipt's read budget.
                if mixed_classes {
                    queries.push_back(query);
                } else {
                    queries.push_front(query);
                }
            }
        }
        Ok(debits)
    }
}

/// With a count, a short page can still have a successor. Without a count
/// Kraken returns up to fifty entries and an empty final page is valid.
fn next_offset(window: &rest::Window, len: usize, count: Option<u64>) -> Result<Option<u64>> {
    let offset = window.ofs.unwrap_or_default();
    let end = offset
        .checked_add(len as u64)
        .ok_or_else(|| KrakenError::Parse("history offset overflow".into()))?;
    if len == 0 && count.is_some_and(|count| count > end) {
        return Err(KrakenError::Parse(
            "history page ended before its reported count".into(),
        ));
    }
    Ok(count
        .map_or(len == HISTORY_PAGE_SIZE, |count| end < count)
        .then_some(end))
}

#[cfg(test)]
mod tests {
    mod indexed;

    use super::*;
    use crate::commands::test_support::{fixture, venue_ctx};
    use serde_json::{Value, json};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, method, path},
    };

    async fn page(server: &MockServer, endpoint: &str, args: Value, result: Value) {
        Mock::given(method("POST"))
            .and(path(format!("/0/private/{endpoint}")))
            .and(body_partial_json(args))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"error":[], "result":result})),
            )
            .up_to_n_times(1)
            .expect(1)
            .mount(server)
            .await;
    }

    fn fixture_row(file: &str, key: &str) -> Value {
        fixture(file)["result"][key]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone()
    }

    async fn history_with_links(links: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        let mut fill = fixture_row("TradesHistory.json", "trades");
        fill["time"] = json!(150.25);
        fill["maker"] = json!(true);
        fill["ledgers"] = json!(links);
        page(
            &server,
            "TradesHistory",
            json!({"ledgers":true}),
            json!({"trades":{"T1":fill},"count":1}),
        )
        .await;
        server
    }

    async fn assert_receipt_parse_error(server: &MockServer, expected: &str) {
        let error = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Window {
                start: 100,
                end: 200,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(error, KrakenError::Parse(ref message) if message == expected),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_fill_with_no_ledger_links_cannot_produce_a_receipt() {
        let server = history_with_links(&[]).await;
        assert_receipt_parse_error(&server, "fill T1 has no ledger links").await;
    }

    #[tokio::test]
    async fn a_missing_linked_debit_cannot_produce_a_partial_receipt() {
        let server = history_with_links(&["L1", "L2"]).await;
        let debit = fixture_row("Ledgers.json", "ledger");
        page(
            &server,
            "Ledgers",
            json!({}),
            json!({"ledger":{"L1":debit},"count":1}),
        )
        .await;
        page(
            &server,
            "Ledgers",
            json!({"aclass":"tokenized_asset"}),
            json!({"ledger":{},"count":0}),
        )
        .await;
        assert_receipt_parse_error(&server, "fill T1 has incomplete ledger entries").await;
    }

    #[tokio::test]
    async fn an_empty_ledger_page_before_the_reported_count_is_incomplete() {
        let server = history_with_links(&["L1"]).await;
        page(
            &server,
            "Ledgers",
            json!({}),
            json!({"ledger":{},"count":1}),
        )
        .await;
        assert_receipt_parse_error(&server, "history page ended before its reported count").await;
    }

    #[tokio::test]
    async fn four_distant_fills_report_the_span_and_whether_order_ids_can_be_split() {
        for (groups, can_split) in [
            (vec![vec![100, 200, 300, 400]], false),
            (vec![vec![100, 200, 300, 400], vec![]], false),
            (vec![vec![100], vec![200], vec![300], vec![400]], true),
        ] {
            let server = MockServer::start().await;
            let mut orders = serde_json::Map::new();
            let mut fills = serde_json::Map::new();
            for (index, times) in groups.iter().enumerate() {
                let owner = format!("ORDER-{index}");
                let mut links = Vec::new();
                for time in times {
                    let id = format!("F{time}");
                    let mut fill = fixture_row("TradesHistory.json", "trades");
                    fill["time"] = json!(time);
                    fill["ordertxid"] = json!(owner);
                    fills.insert(id.clone(), fill);
                    links.push(id);
                }
                let mut order =
                    fixture("QueryOrders.json")["result"]["OBCMZD-JIEE7-77TH3F"].clone();
                if links.is_empty() {
                    order["vol_exec"] = json!("0");
                }
                order["trades"] = json!(links);
                orders.insert(owner, order);
            }
            let selected = orders.keys().cloned().map(TxId::from).collect();
            page(&server, "QueryOrders", json!({}), Value::Object(orders)).await;
            page(&server, "QueryTrades", json!({}), Value::Object(fills)).await;
            let error = venue_ctx(server.uri(), "test-api-key")
                .venues
                .spot()
                .account()
                .fees_paid(PaidSelection::Orders(selected))
                .await
                .unwrap_err();
            let KrakenError::Validation(message) = error else {
                panic!("expected validation, got {error}")
            };
            assert!(message.contains("4 separate fill windows"), "{message}");
            assert!(message.contains("--start 99 --end 401"), "{message}");
            assert_eq!(
                message.contains("Split the order IDs"),
                can_split,
                "{message}"
            );
            assert_eq!(server.received_requests().await.unwrap().len(), 2);
        }
    }

    fn linked_fills(start: usize, links: usize) -> serde_json::Map<String, Value> {
        let mut fill = fixture_row("TradesHistory.json", "trades");
        fill["time"] = json!(150);
        fill["maker"] = json!(true);
        (start..start + HISTORY_PAGE_SIZE)
            .map(|i| {
                fill["ledgers"] =
                    json!((0..links).map(|j| format!("L{i}-{j}")).collect::<Vec<_>>());
                (format!("F{i}"), fill.clone())
            })
            .collect()
    }

    #[tokio::test]
    async fn a_window_with_too_many_reported_fills_or_links_stops_after_the_first_page() {
        for (count, links) in [(400, 1), (200, 1), (150, 3), (u64::MAX, 2)] {
            let server = MockServer::start().await;
            page(
                &server,
                "TradesHistory",
                json!({"ledgers":true}),
                json!({"trades":linked_fills(0, links),"count":count}),
            )
            .await;
            let error = venue_ctx(server.uri(), "test-api-key")
                .venues
                .spot()
                .account()
                .fees_paid(PaidSelection::Window {
                    start: 100,
                    end: 200,
                })
                .await
                .unwrap_err();
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
            assert!(
                matches!(error, KrakenError::Validation(ref message) if message.contains("wait") && message.contains("narrower")),
                "{error}"
            );
        }
    }

    #[tokio::test]
    async fn a_hundred_one_link_fills_fit_in_four_pages() {
        let server = MockServer::start().await;
        let mut debit = fixture_row("Ledgers.json", "ledger");
        debit["fee"] = json!("0.01");
        debit["asset"] = json!("ZUSD");
        for start in [0, 50] {
            let params = if start == 0 {
                json!({})
            } else {
                json!({"ofs":start})
            };
            page(
                &server,
                "TradesHistory",
                params.clone(),
                json!({"trades":linked_fills(start, 1),"count":100}),
            )
            .await;
            let ledger = (start..start + 50)
                .map(|i| (format!("L{i}-0"), debit.clone()))
                .collect::<serde_json::Map<_, _>>();
            page(
                &server,
                "Ledgers",
                params,
                json!({"ledger":ledger, "count":100}),
            )
            .await;
        }
        let receipt = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Window {
                start: 100,
                end: 200,
            })
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(receipt).unwrap()["totals"]["USD"],
            "1.00"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn a_complete_trade_page_can_already_have_too_many_linked_debits() {
        let server = MockServer::start().await;
        page(
            &server,
            "TradesHistory",
            json!({}),
            json!({"trades":linked_fills(0, 7),"count":50}),
        )
        .await;
        let error = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Window {
                start: 100,
                end: 200,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(error, KrakenError::Validation(ref message) if message.contains("7 ledger pages")),
            "{error}"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_ledger_uses_the_budget_left_by_trade_history() {
        let server = history_with_links(&["WANTED"]).await;
        let debit = fixture_row("Ledgers.json", "ledger");
        for offset in 0..6 {
            let args = if offset == 0 {
                json!({})
            } else {
                json!({"ofs":offset})
            };
            page(
                &server,
                "Ledgers",
                args,
                json!({"ledger":{format!("OTHER-{offset}"):debit},"count":7}),
            )
            .await;
        }
        let error = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Window {
                start: 100,
                end: 200,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(error, KrakenError::Validation(ref message) if message.contains("narrower"))
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 7);
    }

    #[tokio::test]
    async fn a_venue_rate_limit_on_the_second_page_propagates_immediately() {
        let server = MockServer::start().await;
        let fill = fixture_row("TradesHistory.json", "trades");
        page(
            &server,
            "TradesHistory",
            json!({}),
            json!({"trades":{"FIRST":fill},"count":2}),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/0/private/TradesHistory"))
            .and(body_partial_json(json!({"ofs":1})))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"error":["EAPI:Rate limit exceeded"]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let error = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Window {
                start: 100,
                end: 200,
            })
            .await
            .unwrap_err();
        assert_eq!(error.category(), crate::errors::ErrorCategory::RateLimit);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn an_order_receipt_selects_its_fills_and_reports_unfilled_ids() {
        let server = MockServer::start().await;
        let trades = fixture("TradesHistory.json");
        let mut fill = trades["result"]["trades"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        let queried = fixture("QueryOrders.json");
        let mut order = queried["result"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        order["trades"] = json!(["FIRST"]);
        let mut unfilled = order.clone();
        unfilled["vol_exec"] = json!("0");
        unfilled["trades"] = json!([]);
        page(
            &server,
            "QueryOrders",
            json!({"trades":true, "consolidate_taker":false}),
            json!({"SELECTED":order, "NO-FILLS":unfilled}),
        )
        .await;
        fill["ordertxid"] = json!("SELECTED");
        fill["time"] = json!(150.25);
        page(
            &server,
            "QueryTrades",
            json!({"txid":"FIRST"}),
            json!({"FIRST":fill}),
        )
        .await;
        fill["ledgers"] = json!(["LINKED"]);
        let mut other = fill.clone();
        other["ordertxid"] = json!("UNRELATED");
        other["ledgers"] = json!(["UNRELATED-LEDGER"]);
        page(
            &server,
            "TradesHistory",
            json!({"start":149,"end":151,"ledgers":true,"consolidate_taker":false}),
            json!({"trades":{"FIRST":fill,"SECOND":other},"count":150000}),
        )
        .await;
        let entries = fixture("Ledgers.json");
        let mut debit = entries["result"]["ledger"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        debit["asset"] = json!("ZUSD");
        debit["fee"] = json!("0.123456789012345678");
        page(
            &server,
            "Ledgers",
            json!({}),
            json!({"ledger":{"LINKED":debit},"count":1}),
        )
        .await;
        let orders = ["SELECTED", "NO-FILLS"]
            .map(TxId::new)
            .into_iter()
            .collect();
        let report = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Orders(orders))
            .await
            .unwrap();
        let receipt = serde_json::to_value(report).unwrap();
        assert_eq!(receipt["orders_without_fills"], json!(["NO-FILLS"]));
        assert!(receipt["orders"].get("UNRELATED").is_none());
        assert_eq!(receipt["totals"]["USD"], "0.123456789012345678");
    }

    #[tokio::test]
    async fn omitted_order_is_incomplete_even_if_another_order_is_unfilled() {
        let server = MockServer::start().await;
        let mut open = fixture("QueryOrders.json")["result"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        open["vol_exec"] = json!("0");
        open["trades"] = json!([]);
        page(&server, "QueryOrders", json!({}), json!({"OPEN":open})).await;
        let requested = ["OPEN", "MISSING"].map(TxId::new).into_iter().collect();
        let error = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Orders(requested))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("omitted requested order MISSING")
        );
    }

    #[tokio::test]
    async fn a_partial_second_keeps_only_fills_already_executed_and_pins_later_pages() {
        let as_of = DateTime::from_timestamp(150, 500_000_000).unwrap();
        for first_eligible in [49, 199] {
            let server = MockServer::start().await;
            let history_pages = if first_eligible == 49 { 1 } else { 4 };
            for offset in (0..history_pages * HISTORY_PAGE_SIZE).step_by(HISTORY_PAGE_SIZE) {
                let mut trades = linked_fills(offset, 1);
                for (i, fill) in trades.values_mut().enumerate() {
                    fill["time"] = if offset + i < first_eligible {
                        json!(150.75)
                    } else {
                        json!(150.25)
                    };
                }
                let query = if offset == 0 {
                    json!({"start":150,"end":151})
                } else {
                    json!({"end":"F0","ofs":offset})
                };
                page(
                    &server,
                    "TradesHistory",
                    query,
                    json!({"trades":trades,"count":200}),
                )
                .await;
            }
            if first_eligible == 199 {
                let debit = fixture_row("Ledgers.json", "ledger");
                page(
                    &server,
                    "Ledgers",
                    json!({}),
                    json!({"ledger":{"L199-0":debit},"count":1}),
                )
                .await;
            }
            let account = venue_ctx(server.uri(), "test-api-key")
                .venues
                .spot()
                .account();
            let result = ReceiptReader::new(&account, reader::ReceiptScope::TimeRange)
                .paid_window(FillWindow::through(150, 155, as_of).unwrap())
                .await;
            if first_eligible == 49 {
                assert!(
                    matches!(result, Err(KrakenError::Validation(message)) if message.contains("4 ledger pages"))
                );
                assert_eq!(server.received_requests().await.unwrap().len(), 1);
            } else {
                assert_eq!(result.unwrap().len(), 1);
                assert_eq!(server.received_requests().await.unwrap().len(), 5);
            }
        }
        assert!(FillWindow::through(151, 155, as_of).is_none());
    }

    #[test]
    fn an_explicit_end_keeps_the_same_cutoff_when_the_clock_advances() {
        for second in [150, 151] {
            let now = DateTime::from_timestamp(second, 500_000_000).unwrap();
            let window = FillWindow::through(149, 150, now).unwrap();
            assert_eq!(window.end, 150);
        }
    }

    #[tokio::test]
    async fn paid_receipt_uses_each_linked_ledger_debit_across_pages() {
        let server = MockServer::start().await;
        let mut fill = fixture_row("TradesHistory.json", "trades");
        fill["ordertxid"] = json!("ORDER");
        fill["pair"] = json!("TSLAx/USD");
        fill["aclass"] = json!("tokenized_asset");
        fill["time"] = json!(150.25);
        fill["vol"] = json!("0.25");
        fill.as_object_mut().unwrap().remove("maker");
        fill["ledgers"] = json!(["L1"]);
        page(
            &server,
            "TradesHistory",
            json!({"start":100,"end":200,"ledgers":true,"consolidate_taker":false}),
            json!({"trades":{"T1":fill},"count":2}),
        )
        .await;
        fill["maker"] = json!(false);
        page(
            &server,
            "QueryTrades",
            json!({"txid":"T1"}),
            json!({"T1":fill}),
        )
        .await;
        fill["maker"] = json!(true);
        fill["vol"] = json!("0.5");
        fill["ledgers"] = json!(["L2", "L3"]);
        page(
            &server,
            "TradesHistory",
            json!({"ofs":1}),
            json!({"trades":{"T2":fill},"count":2}),
        )
        .await;

        let mut entry = fixture_row("Ledgers.json", "ledger");
        entry["asset"] = json!("ZUSD");
        entry["fee"] = json!("0.0158");
        page(
            &server,
            "Ledgers",
            json!({}),
            json!({"ledger":{"L1":entry},"count":350}),
        )
        .await;
        entry["fee"] = json!("0");
        page(
            &server,
            "Ledgers",
            json!({"ofs":1}),
            json!({"ledger":{"L2":entry},"count":350}),
        )
        .await;
        entry["aclass"] = json!("tokenized_asset");
        entry["asset"] = json!("TSLAx");
        entry["fee"] = json!("-0.00000001");
        page(
            &server,
            "Ledgers",
            json!({"aclass":"tokenized_asset"}),
            json!({"ledger":{"OTHER":entry},"count":2}),
        )
        .await;
        page(
            &server,
            "Ledgers",
            json!({"aclass":"tokenized_asset","ofs":1}),
            json!({"ledger":{"L3":entry},"count":2}),
        )
        .await;
        let report = venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fees_paid(PaidSelection::Window {
                start: 100,
                end: 200,
            })
            .await
            .unwrap();
        let published = serde_json::to_value(report).unwrap();
        assert_eq!(published["orders"]["ORDER"]["maker_volume"], "0.5");
        assert_eq!(published["orders"]["ORDER"]["taker_volume"], "0.25");
        assert_eq!(
            published["totals"],
            json!({"USD":"0.0158","TSLAx":"-0.00000001"})
        );
        let requests = server.received_requests().await.unwrap();
        let ledger_pages: Vec<_> = requests
            .iter()
            .filter(|request| request.url.path().ends_with("/Ledgers"))
            .map(|request| {
                let body: Value = request.body_json().unwrap();
                (body["aclass"].clone(), body["ofs"].clone())
            })
            .collect();
        assert_eq!(
            ledger_pages,
            [
                (Value::Null, Value::Null),
                (json!("tokenized_asset"), Value::Null),
                (Value::Null, json!(1)),
                (json!("tokenized_asset"), json!(1)),
            ]
        );
        assert_eq!(published["orders"]["ORDER"]["fees"], published["totals"]);
    }
}
