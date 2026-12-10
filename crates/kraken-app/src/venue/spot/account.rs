//! The signed-in Spot account's own data.

mod fees;
mod paid;
mod tables;

use crate::{
    errors::{KrakenError, Result},
    venue::{Venue, rest_bridge},
};
use chrono::{DateTime, Utc};
use kraken_contract::{
    account as args,
    value_types::{CliWire, Closetime, L3Depth, Pagination, ReportFormat, ReportType, TradeType},
};
use kraken_rest::{
    Id, Pair, UnixTime,
    spot::{
        OrderStatus, SpotRest,
        account::{
            self as rest, Balances, ClosedOrders, CreditLines, ExportCreated, ExportRemoved,
            ExportStatus, ExtendedBalances, Ledger, Level3, OpenOrders, Positions, QueriedFills,
            QueriedLedger, QueriedOrders, TradeBalance, TradeVolume, TradesHistory,
        },
    },
};
use kraken_types::TxId;
use kraken_workspace::session::{OrderProgress, VenueFill, VenueOrder};
use rust_decimal::Decimal;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Kraken accepts up to 50 transaction IDs per `QueryOrders` call.
const QUERY_ORDERS_CAP: usize = 50;

pub(crate) struct Account(pub(super) Venue<SpotRest>);

/// What the venue answered for the txids one [`Account::orders_by_txid`] named.
#[derive(Default)]
pub(crate) struct OrderVerdicts {
    /// By txid; missing orders and invalid execution volumes are absent.
    pub(crate) answered: HashMap<TxId, VenueOrder>,
    /// Asked in a request that failed, so the venue's verdict is unknown.
    pub(crate) unread: HashSet<TxId>,
    /// Why each failed request failed, in the order they were sent.
    pub(crate) failures: Vec<KrakenError>,
}

impl Account {
    pub(crate) async fn balance(&self, args: args::Balance) -> Result<Balances> {
        let query = rest::BalanceQuery {
            rebase_multiplier: rest_bridge::rebase(&args.rebase),
        };
        self.0.sign(&query).await
    }

    /// Every asset's balance as the venue states it, without a rebase.
    pub(crate) async fn balances(&self) -> Result<Balances> {
        self.0.sign(&rest::BalanceQuery::default()).await
    }

    /// [`Self::balances`] keyed by modern asset code. The venue answers in
    /// legacy X/Z codes (`ZUSD`, `XXBT`, `XXDG`) while every ledger event uses
    /// the modern form, so one spelling per asset reaches the journal.
    pub(crate) async fn balances_by_asset(&self) -> Result<BTreeMap<String, Decimal>> {
        Ok(self
            .balances()
            .await?
            .iter()
            .map(|(asset, amount)| (asset.to_string(), *amount))
            .collect())
    }

    pub(crate) async fn extended_balance(&self) -> Result<ExtendedBalances> {
        self.0.sign(&rest::ExtendedBalanceQuery::default()).await
    }

    pub(crate) async fn orderbook_l3(&self, args: args::OrderbookL3) -> Result<Level3> {
        let args::OrderbookL3 { pair, depth } = args;
        let query = rest::Level3Query {
            pair: Pair::from(pair),
            depth: Some(l3_depth(depth)),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn credit_lines(&self, args: args::CreditLines) -> Result<CreditLines> {
        let query = rest::CreditLinesQuery {
            rebase_multiplier: rest_bridge::rebase(&args.rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn trade_balance(&self, args: args::TradeBalance) -> Result<TradeBalance> {
        let args::TradeBalance { asset, rebase } = args;
        let query = rest::TradeBalanceQuery {
            asset,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    /// The account's free margin for orders in `asset`: Kraken's `mfo`, else
    /// `mf`.
    pub(crate) async fn free_margin(&self, asset: impl Into<String>) -> Result<Decimal> {
        let query = rest::TradeBalanceQuery {
            asset: Some(asset.into()),
            ..rest::TradeBalanceQuery::default()
        };
        let balance: TradeBalance = self.0.sign(&query).await?;
        Ok(balance.free_margin_original.unwrap_or(balance.free_margin))
    }

    /// The trade balance in Kraken's default asset, without a rebase.
    pub(crate) async fn default_trade_balance(&self) -> Result<TradeBalance> {
        self.0.sign(&rest::TradeBalanceQuery::default()).await
    }

    pub(crate) async fn open_orders(&self, args: args::OpenOrders) -> Result<OpenOrders> {
        let args::OpenOrders {
            timestamps: _,
            trades,
            userref,
            cl_ord_id,
            rebase,
        } = args;
        let query = rest::OpenOrdersQuery {
            trades,
            userref,
            cl_ord_id,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn closed_orders(&self, args: args::ClosedOrders) -> Result<ClosedOrders> {
        let args::ClosedOrders {
            timestamps: _,
            trades,
            page,
            userref,
            cl_ord_id,
            closetime,
            consolidate_taker,
            rebase,
        } = args;
        let query = rest::ClosedOrdersQuery {
            trades,
            userref,
            cl_ord_id,
            window: window(page),
            closetime: closetime.map(close_time),
            consolidate_taker,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn query_orders(&self, args: args::QueryOrders) -> Result<QueriedOrders> {
        let args::QueryOrders {
            timestamps: _,
            txids,
            trades,
            userref,
            consolidate_taker,
            rebase,
        } = args;
        let query = rest::QueryOrdersQuery {
            txid: txids.into_iter().map(Into::into).collect(),
            trades,
            userref,
            consolidate_taker: consolidate_taker.then_some(true),
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    /// The venue's verdict on each order named, asked 50 at a time in order. A
    /// failed request costs only its own txids.
    pub(crate) async fn orders_by_txid(&self, txids: &[TxId]) -> OrderVerdicts {
        let mut verdicts = OrderVerdicts::default();
        for chunk in txids.chunks(QUERY_ORDERS_CAP) {
            match self.query_orders_by_txid(chunk).await {
                Ok(answered) => verdicts.answered.extend(answered),
                Err(err) => {
                    verdicts.unread.extend(chunk.iter().cloned());
                    verdicts.failures.push(err);
                }
            }
        }
        verdicts
    }

    async fn query_orders_by_txid(&self, txids: &[TxId]) -> Result<HashMap<TxId, VenueOrder>> {
        let query = rest::QueryOrdersQuery {
            txid: txids
                .iter()
                .map(|txid| Id::from(txid.as_str()))
                .collect::<Vec<_>>()
                .into(),
            ..rest::QueryOrdersQuery::default()
        };
        let answered: QueriedOrders = self.0.sign(&query).await?;
        Ok(answered
            .iter()
            .filter(|(_, order)| order.volume_executed >= Decimal::ZERO)
            .map(|(txid, order)| (TxId::new(txid.to_string()), venue_order(order)))
            .collect())
    }

    /// The account's fills from `from` to `to`. Kraken bounds the history in
    /// whole seconds, start exclusive and end inclusive, so the reply can hold
    /// fills up to a second either side; the caller cuts it to its instants.
    pub(crate) async fn trades_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<VenueFill>> {
        let query = rest::TradesHistoryQuery {
            window: rest::Window {
                start: Some(rest::Bound::Time(whole_second_at_or_after(from) - 1)),
                end: Some(rest::Bound::Time(whole_second_at_or_after(to))),
                ..rest::Window::default()
            },
            ..rest::TradesHistoryQuery::default()
        };
        Ok(venue_fills(self.0.sign(&query).await?))
    }

    pub(crate) async fn trades_history(&self, args: args::TradesHistory) -> Result<TradesHistory> {
        let args::TradesHistory {
            timestamps: _,
            trade_type,
            trades,
            consolidate_taker,
            ledgers,
            page,
            rebase,
        } = args;
        let query = rest::TradesHistoryQuery {
            filter: trade_type.map(trade_filter),
            trades,
            consolidate_taker: consolidate_taker.then_some(true),
            ledgers,
            window: window(page),
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn query_trades(&self, args: args::QueryTrades) -> Result<QueriedFills> {
        let args::QueryTrades {
            timestamps: _,
            txids,
            trades,
            rebase,
        } = args;
        let query = rest::QueryTradesQuery {
            txid: txids.into_iter().map(Into::into).collect(),
            trades,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn positions(&self, args: args::Positions) -> Result<Positions> {
        let args::Positions {
            timestamps: _,
            txid,
            show_pnl,
            consolidation,
            rebase,
        } = args;
        let query = rest::OpenPositionsQuery {
            txid: txid.into_iter().map(Into::into).collect(),
            docalcs: show_pnl,
            consolidation,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn ledgers(&self, args: args::Ledgers) -> Result<Ledger> {
        let args::Ledgers {
            timestamps: _,
            asset,
            ledger_type,
            asset_class,
            page,
            rebase,
        } = args;
        let query = rest::LedgerQuery {
            asset,
            aclass: asset_class.map(rest_bridge::asset_class),
            entry_type: ledger_type.map(|filter| filter.as_wire()),
            window: window(page),
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn query_ledgers(&self, args: args::QueryLedgers) -> Result<QueriedLedger> {
        let args::QueryLedgers {
            timestamps: _,
            ids,
            trades,
            rebase,
        } = args;
        let query = rest::QueryLedgerQuery {
            id: ids.into_iter().map(Into::into).collect(),
            trades,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn volume(&self, args: args::Volume) -> Result<TradeVolume> {
        let args::Volume { pair, rebase } = args;
        let query = rest::TradeVolumeQuery {
            pair: rest::FeePairs::Spot(pair.into_iter().map(Pair::from).collect()),
            fee_schedule: None,
            rebase_multiplier: rest_bridge::rebase(&rebase),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn export_report(&self, args: args::ExportReport) -> Result<ExportCreated> {
        let args::ExportReport {
            report,
            description,
            format,
            fields,
            starttm,
            endtm,
        } = args;
        let request = rest::AddExport {
            report: export_kind(report),
            description,
            format: export_format(format),
            fields,
            starttm: starttm
                .as_deref()
                .map(|t| unix_seconds("--starttm", t))
                .transpose()?,
            endtm: endtm
                .as_deref()
                .map(|t| unix_seconds("--endtm", t))
                .transpose()?,
        };
        self.0.sign(&request).await
    }

    pub(crate) async fn export_status(&self, args: args::ExportStatus) -> Result<ExportStatus> {
        let query = rest::ExportStatusQuery {
            report: export_kind(args.report),
        };
        self.0.sign(&query).await
    }

    /// The finished report's archive, as sent.
    pub(crate) async fn export_archive(&self, report_id: String) -> Result<Vec<u8>> {
        let request = rest::RetrieveExport { id: report_id };
        self.0.download(&request).await
    }

    pub(crate) async fn export_delete(&self, args: args::ExportDelete) -> Result<ExportRemoved> {
        let request = rest::RemoveExport {
            id: args.report_id,
            removal: rest::Removal::Delete,
        };
        self.0.sign(&request).await
    }
}

fn whole_second_at_or_after(at: DateTime<Utc>) -> i64 {
    at.timestamp() + i64::from(at.timestamp_subsec_nanos() > 0)
}

/// One order as a fold reads it: Kraken reports nothing further once it is
/// closed, cancelled or expired.
fn venue_order(order: &rest::Order) -> VenueOrder {
    let progress = match order.status {
        OrderStatus::Closed | OrderStatus::Canceled | OrderStatus::Expired => OrderProgress::Done {
            closed_at: order.closetm.as_ref().and_then(UnixTime::to_utc),
        },
        OrderStatus::Pending
        | OrderStatus::Open
        | OrderStatus::CancelRequestedWithVendor
        | OrderStatus::PendingAmend => OrderProgress::Working,
    };
    VenueOrder {
        progress,
        volume_executed: order.volume_executed,
        cost: order.cost,
        fee: order.fee,
        price: order.price,
    }
}

/// Venue fills into the reconciliation shape. A fill whose time is out of
/// range is skipped with a warning — one odd entry must not lose the rest.
fn venue_fills(history: TradesHistory) -> Vec<VenueFill> {
    history
        .trades
        .into_iter()
        .filter_map(|(txid, fill)| {
            let Some(time) = fill.time.to_utc() else {
                tracing::warn!(txid = %txid, "skipping a venue fill with an unreadable time");
                return None;
            };
            Some(VenueFill {
                txid: txid.to_string(),
                order_txid: fill.ordertxid.to_string(),
                pair: fill.pair.into(),
                side: fill.side,
                volume: fill.vol,
                price: fill.price,
                fee: fill.fee,
                cost: fill.cost,
                time,
            })
        })
        .collect()
}

fn window(page: Pagination) -> rest::Window {
    let Pagination {
        start,
        end,
        offset,
        without_count,
    } = page;
    rest::Window {
        start: start.map(Into::into),
        end: end.map(Into::into),
        ofs: offset,
        without_count,
    }
}

fn close_time(time: Closetime) -> rest::CloseTime {
    match time {
        Closetime::Open => rest::CloseTime::Open,
        Closetime::Close => rest::CloseTime::Close,
        Closetime::Both => rest::CloseTime::Both,
    }
}

fn trade_filter(filter: TradeType) -> rest::TradeFilter {
    match filter {
        TradeType::All => rest::TradeFilter::All,
        TradeType::AnyPosition => rest::TradeFilter::AnyPosition,
        TradeType::ClosedPosition => rest::TradeFilter::ClosedPosition,
        TradeType::ClosingPosition => rest::TradeFilter::ClosingPosition,
        TradeType::NoPosition => rest::TradeFilter::NoPosition,
    }
}

fn l3_depth(depth: L3Depth) -> u32 {
    match depth {
        L3Depth::Full => 0,
        L3Depth::D10 => 10,
        L3Depth::D25 => 25,
        L3Depth::D100 => 100,
        L3Depth::D250 => 250,
        L3Depth::D1000 => 1000,
    }
}

fn export_kind(report: ReportType) -> rest::ExportReportKind {
    match report {
        ReportType::Trades => rest::ExportReportKind::Trades,
        ReportType::Ledgers => rest::ExportReportKind::Ledgers,
    }
}

fn export_format(format: ReportFormat) -> rest::ExportFormat {
    match format {
        ReportFormat::Csv => rest::ExportFormat::Csv,
        ReportFormat::Tsv => rest::ExportFormat::Tsv,
    }
}

/// An export window bound, which Kraken takes as whole Unix seconds.
fn unix_seconds(flag: &str, raw: &str) -> Result<i64> {
    raw.parse().map_err(|_| {
        KrakenError::Validation(format!(
            "{flag} {raw:?} is not a Unix timestamp in whole seconds"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::test_support::{order_row, venue_ctx},
        output::OwnTable,
    };
    use rust_decimal_macros::dec;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    fn verdict(fields: serde_json::Value) -> VenueOrder {
        venue_order(&serde_json::from_value(order_row(fields)).unwrap())
    }

    #[test]
    fn only_a_closed_cancelled_or_expired_order_is_done() {
        for status in ["closed", "canceled", "expired"] {
            assert!(
                matches!(
                    verdict(json!({ "status": status })).progress,
                    OrderProgress::Done { .. }
                ),
                "{status}"
            );
        }
        for status in ["pending", "open"] {
            assert_eq!(
                verdict(json!({ "status": status })).progress,
                OrderProgress::Working,
                "{status}"
            );
        }
    }

    #[test]
    fn a_done_order_keeps_its_sub_second_close_time() {
        let order = verdict(json!({ "status": "closed", "closetm": 1754560000.25f64 }));
        assert_eq!(
            order.progress,
            OrderProgress::Done {
                closed_at: DateTime::from_timestamp(1754560000, 250_000_000)
            }
        );
    }

    #[test]
    fn a_venue_fill_keeps_its_txid_amounts_and_sub_second_time() {
        let history = serde_json::from_value(json!({
            "trades": {
                "TAAAAA-11111-000001": {
                    "ordertxid": "OAAAAA-11111-000001",
                    "pair": "XXBTZUSD",
                    "time": 1767225600.5,
                    "type": "buy",
                    "ordertype": "limit",
                    "price": "50000.0",
                    "cost": "5000.0",
                    "fee": "13.0",
                    "vol": "0.1",
                    "misc": ""
                }
            },
            "count": 1
        }))
        .unwrap();
        let fills = venue_fills(history);
        assert_eq!(fills[0].txid, "TAAAAA-11111-000001");
        assert_eq!(fills[0].volume, dec!(0.1));
        assert_eq!(fills[0].side, kraken_core::OrderSide::Buy);
        assert_eq!(
            fills[0].time,
            DateTime::from_timestamp(1767225600, 500_000_000).unwrap()
        );
    }

    /// Regression: one resting `--price +5%` trailing stop failed the whole
    /// list with a parse error.
    #[tokio::test]
    async fn open_orders_list_a_trailing_stop_at_its_percent_offset() {
        let server = MockServer::start().await;
        let mut row = order_row(json!({ "stopprice": "61572.4" }));
        row["descr"]["ordertype"] = json!("trailing-stop");
        row["descr"]["price"] = json!("+5.0000%");
        Mock::given(method("POST"))
            .and(path("/0/private/OpenOrders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [], "result": { "open": { "OTRAIL-00001-AAAAAA": row } }
            })))
            .mount(&server)
            .await;
        let ctx = venue_ctx(server.uri(), "test-api-key");
        let open = ctx
            .venues
            .spot()
            .account()
            .open_orders(args::OpenOrders {
                timestamps: Default::default(),
                trades: false,
                userref: None,
                cl_ord_id: None,
                rebase: kraken_contract::value_types::RebaseOpts {
                    rebase_multiplier: None,
                },
            })
            .await
            .unwrap();
        let published = serde_json::to_value(&open).unwrap();
        assert_eq!(
            published["open"]["OTRAIL-00001-AAAAAA"]["descr"]["price"],
            "+5.0000%"
        );
        let row = &open.table().rows[0];
        assert_eq!(row[4], "+5.0000%");
        assert_eq!(row[6], "trailing-stop");
    }

    async fn history_bounds(from: &str, to: &str) -> (serde_json::Value, serde_json::Value) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/TradesHistory"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [], "result": { "trades": {}, "count": 0 }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let ctx = venue_ctx(server.uri(), "test-api-key");
        ctx.venues
            .spot()
            .account()
            .trades_between(from.parse().unwrap(), to.parse().unwrap())
            .await
            .unwrap();
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        (body["start"].clone(), body["end"].clone())
    }

    /// Kraken's start bound is exclusive and its end inclusive, both whole
    /// seconds: the request must still reach both ends of the span.
    #[tokio::test]
    async fn the_history_request_covers_the_span_in_whole_seconds() {
        assert_eq!(
            history_bounds("2026-01-01T00:00:00.700Z", "2026-01-01T00:10:00.200Z").await,
            (json!(1767225600), json!(1767226201))
        );
        assert_eq!(
            history_bounds("2026-01-01T00:00:00Z", "2026-01-01T00:10:00Z").await,
            (json!(1767225599), json!(1767226200))
        );
    }
}
