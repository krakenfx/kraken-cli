//! Pins every REST command's published output — JSON payload and table
//! projection — against captured venue payloads, so a change to how the REST
//! layer decodes can never reshape what callers read unnoticed.
//!
//! Data-driven: a case is an argv plus the venue routes it hits. Adding
//! coverage is adding a row.

use super::test_support::{
    assert_output_schema, fixture, mount_at, mount_private, parse, venue_ctx,
};
use serde_json::json;
use wiremock::MockServer;

/// A venue route: requests to `path` (carrying `query`, when set) answer with
/// the fixture file at `fixture`, relative to the REST client's fixtures.
#[derive(Clone, Copy)]
struct Route {
    path: &'static str,
    query: Option<(&'static str, &'static str)>,
    fixture: &'static str,
}

const fn at(path: &'static str, fixture: &'static str) -> Route {
    Route {
        path,
        query: None,
        fixture,
    }
}

const fn at_query(
    path: &'static str,
    query: (&'static str, &'static str),
    fixture: &'static str,
) -> Route {
    Route {
        path,
        query: Some(query),
        fixture,
    }
}

struct Case {
    name: &'static str,
    argv: &'static [&'static str],
    answers: Answers,
}

/// The venue endpoints one case hits, each answered by its fixture.
enum Answers {
    Public(&'static [Route]),
    /// A private endpoint, by name.
    Private(&'static str),
    /// A Futures trading route and its fixture under `futures/`.
    Futures {
        path: &'static str,
        fixture: &'static str,
    },
    /// A Futures history endpoint, named without its API prefix, and its
    /// fixture under `futures/`.
    History {
        endpoint: &'static str,
        fixture: &'static str,
    },
}

/// The two catalogs `ticker` reads to classify each pair before fetching.
const TICKER_CATALOGS: [Route; 2] = [
    at_query(
        "/0/public/AssetPairs",
        ("aclass", "tokenized_asset"),
        "spot/AssetPairs.tokenized.json",
    ),
    at_query(
        "/0/public/AssetPairs",
        ("aclass", "forex"),
        "spot/AssetPairs.forex.json",
    ),
];

const CASES: &[Case] = &[
    public(
        "status",
        &["status"],
        &[at("/0/public/SystemStatus", "spot/SystemStatus.json")],
    ),
    public(
        "server_time",
        &["server-time"],
        &[at("/0/public/Time", "spot/Time.json")],
    ),
    public(
        "assets",
        &["assets"],
        &[at("/0/public/Assets", "spot/Assets.json")],
    ),
    public(
        "pairs",
        &["pairs"],
        &[at_query(
            "/0/public/AssetPairs",
            ("assetVersion", "1"),
            "spot/AssetPairs.display-names.json",
        )],
    ),
    public(
        "pairs_tokenized",
        &["pairs", "--asset-class", "tokenized_asset"],
        &[at_query(
            "/0/public/AssetPairs",
            ("assetVersion", "1"),
            "spot/AssetPairs.tokenized.display-names.json",
        )],
    ),
    public(
        "ticker",
        &["ticker", "XBTUSD", "ETHUSD"],
        &[
            TICKER_CATALOGS[0],
            TICKER_CATALOGS[1],
            at("/0/public/Ticker", "spot/Ticker.json"),
        ],
    ),
    public(
        "ticker_tokenized",
        &["ticker", "AAPLx/USD", "--asset-class", "tokenized_asset"],
        &[at("/0/public/Ticker", "spot/Ticker.tokenized.json")],
    ),
    public(
        "ticker_forex",
        &["ticker", "EURUSD", "--asset-class", "forex"],
        &[at("/0/public/Ticker", "spot/Ticker.forex.json")],
    ),
    public(
        "ohlc",
        &["ohlc", "XBTUSD", "--interval", "60"],
        &[at("/0/public/OHLC", "spot/OHLC.json")],
    ),
    public(
        "orderbook",
        &["orderbook", "XBTUSD", "--count", "3"],
        &[at("/0/public/Depth", "spot/Depth.json")],
    ),
    public(
        "orderbook_grouped",
        &["orderbook-grouped", "XBTUSD"],
        &[at("/0/public/GroupedBook", "spot/GroupedBook.json")],
    ),
    public(
        "trades",
        &["trades", "XBTUSD", "--count", "3"],
        &[at("/0/public/Trades", "spot/Trades.json")],
    ),
    public(
        "spreads",
        &["spreads", "XBTUSD"],
        &[at("/0/public/Spread", "spot/Spread.json")],
    ),
    // Account reads.
    private("balance", &["balance"], "Balance"),
    private("extended_balance", &["extended-balance"], "BalanceEx"),
    private(
        "orderbook_l3",
        &["orderbook-l3", "BTCUSD", "--depth", "100"],
        "Level3",
    ),
    private("credit_lines", &["credit-lines"], "CreditLines"),
    private(
        "trade_balance",
        &["trade-balance", "--asset", "ZUSD"],
        "TradeBalance",
    ),
    private(
        "workspace_status_default",
        &["workspace", "status", "default"],
        "TradeBalance",
    ),
    private("open_orders", &["open-orders"], "OpenOrders"),
    private("closed_orders", &["closed-orders"], "ClosedOrders"),
    private(
        "query_orders",
        &["query-orders", "OABC12-DEFG3-HIJKL4"],
        "QueryOrders",
    ),
    private("trades_history", &["trades-history"], "TradesHistory"),
    private(
        "query_trades",
        &["query-trades", "TABC12-DEFG3-HIJKL4"],
        "QueryTrades",
    ),
    private("positions", &["positions"], "OpenPositions"),
    // `--consolidation market` answers one row per pair, as an array.
    public(
        "positions_consolidated",
        &["positions", "--consolidation", "market"],
        &[at(
            "/0/private/OpenPositions",
            "spot/OpenPositions.consolidated.synthetic.json",
        )],
    ),
    private("ledgers", &["ledgers"], "Ledgers"),
    private(
        "query_ledgers",
        &["query-ledgers", "LABC12-DEFG3-HIJKL4"],
        "QueryLedgers",
    ),
    private("volume", &["volume", "--pair", "BTCUSD"], "TradeVolume"),
    // TradeVolume, then AssetPairs names each key: xStocks keys in a request of
    // their own.
    public(
        "fees",
        &["fees", "BTC/USD", "AAPLx/USD"],
        &[
            at("/0/private/TradeVolume", "spot/TradeVolume-schedules.json"),
            at_query(
                "/0/public/AssetPairs",
                ("aclass", "tokenized_asset"),
                "spot/AssetPairs-fee-keys-tokenized.json",
            ),
            at_query(
                "/0/public/AssetPairs",
                ("pair", "XXBTZUSD,USDTZUSD"),
                "spot/AssetPairs-fee-keys.json",
            ),
        ],
    ),
    public(
        "fees_side",
        &[
            "fees", "BTC/USD", "--side", "buy", "--volume", "0.001", "--price", "60000",
        ],
        &[
            at("/0/private/TradeVolume", "spot/TradeVolume-schedules.json"),
            at("/0/public/AssetPairs", "spot/AssetPairs-fee-keys.json"),
            at("/0/public/Ticker", "spot/Ticker-fee-key.json"),
            at("/0/public/Assets", "spot/Assets-ZUSD.json"),
        ],
    ),
    private(
        "export_report",
        &[
            "export-report",
            "--report",
            "trades",
            "--description",
            "Q1 trades",
        ],
        "AddExport",
    ),
    private(
        "export_status",
        &["export-status", "--report", "trades"],
        "ExportStatus",
    ),
    private("export_delete", &["export-delete", "ABCD"], "RemoveExport"),
    // Trading that writes no local journal: validate-only placement and the
    // in-place modifications.
    // Kraken's verdict plus the CLI's estimate from the account's rates and
    // the book.
    public(
        "order_buy_validate",
        &[
            "order",
            "buy",
            "BTCUSD",
            "0.001",
            "--type",
            "limit",
            "--price",
            "50000",
            "--validate",
        ],
        &[
            at("/0/private/AddOrder", "spot/AddOrder.json"),
            at("/0/private/TradeVolume", "spot/TradeVolume-schedules.json"),
            at("/0/public/AssetPairs", "spot/AssetPairs-fee-keys.json"),
            at("/0/public/Ticker", "spot/Ticker-fee-key.json"),
            at("/0/public/Assets", "spot/Assets-ZUSD.json"),
        ],
    ),
    // A key without Query Funds: TradeVolume refuses, the verdict stays.
    public(
        "order_buy_validate_cost_unread",
        &[
            "order",
            "buy",
            "BTCUSD",
            "0.001",
            "--type",
            "limit",
            "--price",
            "50000",
            "--validate",
        ],
        &[
            at("/0/private/AddOrder", "spot/AddOrder.json"),
            at(
                "/0/private/TradeVolume",
                "spot/TradeVolume.permission-denied.synthetic.json",
            ),
        ],
    ),
    private(
        "order_amend",
        &[
            "order",
            "amend",
            "--txid",
            "OABC12-DEFG3-HIJKL4",
            "--limit-price",
            "51000",
        ],
        "AmendOrder",
    ),
    private(
        "order_edit",
        &["order", "edit", "OABC12-DEFG3-HIJKL4", "--price", "52000"],
        "EditOrder",
    ),
    private(
        "order_cancel_after",
        &["order", "cancel-after", "60"],
        "CancelAllOrdersAfter",
    ),
    // Funding.
    private(
        "deposit_methods",
        &["deposit", "methods", "BTC"],
        "DepositMethods",
    ),
    private(
        "deposit_addresses",
        &["deposit", "addresses", "BTC", "Bitcoin"],
        "DepositAddresses",
    ),
    private(
        "deposit_status",
        &["deposit", "status", "--asset", "BTC"],
        "DepositStatus",
    ),
    private(
        "withdrawal_methods",
        &["withdrawal", "methods", "--asset", "BTC"],
        "WithdrawMethods",
    ),
    private(
        "withdrawal_addresses",
        &["withdrawal", "addresses", "--asset", "ETH"],
        "WithdrawAddresses",
    ),
    private(
        "withdrawal_info",
        &["withdrawal", "info", "BTC", "my-btc-wallet", "0.5"],
        "WithdrawInfo",
    ),
    private(
        "withdrawal_status",
        &["withdrawal", "status", "--asset", "BTC"],
        "WithdrawStatus",
    ),
    private(
        "withdrawal_cancel",
        &["withdrawal", "cancel", "BTC", "AGBSO6T-WGH4X-CQXB5J"],
        "WithdrawCancel",
    ),
    private(
        "withdraw",
        &["withdraw", "BTC", "my-btc-wallet", "0.1"],
        "Withdraw",
    ),
    private(
        "wallet_transfer",
        &[
            "wallet-transfer",
            "USD",
            "1000",
            "--from",
            "Spot Wallet",
            "--to",
            "Futures Wallet",
        ],
        "WalletTransfer",
    ),
    // Earn.
    private(
        "earn_strategies",
        &["earn", "strategies", "--asset", "ETH"],
        "Earn/Strategies",
    ),
    private(
        "earn_allocations",
        &["earn", "allocations"],
        "Earn/Allocations",
    ),
    private(
        "earn_allocate",
        &["earn", "allocate", "ESXUM7H-SJHQ6-KOBAL7", "1.5"],
        "Earn/Allocate",
    ),
    private(
        "earn_deallocate",
        &["earn", "deallocate", "ESXUM7H-SJHQ6-KOBAL7", "0.5"],
        "Earn/Deallocate",
    ),
    private(
        "earn_allocate_status",
        &["earn", "allocate-status", "ESXUM7H-SJHQ6-KOBAL7"],
        "Earn/AllocateStatus",
    ),
    private(
        "earn_deallocate_status",
        &["earn", "deallocate-status", "ESXUM7H-SJHQ6-KOBAL7"],
        "Earn/DeallocateStatus",
    ),
    // Subaccounts.
    private(
        "subaccount_create",
        &["subaccount", "create", "trading-bot", "bot@example.com"],
        "CreateSubaccount",
    ),
    private(
        "subaccount_transfer",
        &[
            "subaccount",
            "transfer",
            "USD",
            "5000",
            "--from",
            "main",
            "--to",
            "trading-bot",
        ],
        "AccountTransfer",
    ),
    // Futures: trading API at the base URL, history API under it at
    // `/api/history/v3`.
    futures(
        "futures_instruments",
        &["futures", "instruments"],
        "/instruments",
        "trading.get_instruments.json",
    ),
    futures(
        "futures_tickers",
        &["futures", "tickers"],
        "/tickers",
        "trading.get_tickers.json",
    ),
    futures(
        "futures_ticker",
        &["futures", "ticker", "PF_XBTUSD"],
        "/tickers/PF_XBTUSD",
        "trading.get_tickers_symbol.json",
    ),
    futures(
        "futures_orderbook",
        &["futures", "orderbook", "PF_XBTUSD"],
        "/orderbook",
        "trading.get_orderbook.json",
    ),
    futures(
        "futures_history",
        &["futures", "history", "PF_XBTUSD"],
        "/history",
        "trading.get_history.json",
    ),
    futures(
        "futures_feeschedules",
        &["futures", "feeschedules"],
        "/feeschedules",
        "trading.get_feeschedules.json",
    ),
    futures(
        "futures_instrument_status",
        &["futures", "instrument-status"],
        "/instruments/status",
        "trading.get_instruments_status.json",
    ),
    futures(
        "futures_instrument_status_symbol",
        &["futures", "instrument-status", "--symbol", "PF_XBTUSD"],
        "/instruments/PF_XBTUSD/status",
        "trading.get_instruments_symbol_status.json",
    ),
    futures(
        "futures_funding_rates",
        &["futures", "historical-funding-rates", "PI_XBTUSD"],
        "/historical-funding-rates",
        "trading.get_historical-funding-rates.json",
    ),
    futures(
        "futures_trading_instruments",
        &["futures", "trading-instruments"],
        "/trading/instruments",
        "trading.get_trading_instruments.synthetic.json",
    ),
    futures(
        "futures_accounts",
        &["futures", "accounts"],
        "/accounts",
        "trading.get_accounts.json",
    ),
    futures(
        "futures_open_orders",
        &["futures", "open-orders"],
        "/openorders",
        "trading.get_openorders.json",
    ),
    futures(
        "futures_positions",
        &["futures", "positions"],
        "/openpositions",
        "trading.get_openpositions.json",
    ),
    futures(
        "futures_fills",
        &["futures", "fills"],
        "/fills",
        "trading.get_fills.json",
    ),
    futures(
        "futures_leverage",
        &["futures", "leverage"],
        "/leveragepreferences",
        "trading.get_leveragepreferences.json",
    ),
    futures(
        "futures_set_leverage",
        &["futures", "set-leverage", "PF_XBTUSD", "5"],
        "/leveragepreferences",
        "trading.put_leveragepreferences.json",
    ),
    futures(
        "futures_pnl_preferences",
        &["futures", "pnl-preferences"],
        "/pnlpreferences",
        "trading.get_pnlpreferences.json",
    ),
    futures(
        "futures_set_pnl_preference",
        &["futures", "set-pnl-preference", "PF_XBTUSD", "USD"],
        "/pnlpreferences",
        "trading.put_pnlpreferences.json",
    ),
    futures(
        "futures_notifications",
        &["futures", "notifications"],
        "/notifications",
        "trading.get_notifications.json",
    ),
    futures(
        "futures_transfers",
        &["futures", "transfers"],
        "/transfers",
        "trading.get_transfers.synthetic.json",
    ),
    futures(
        "futures_unwind_queue",
        &["futures", "unwind-queue"],
        "/unwindqueue",
        "trading.get_unwindqueue.json",
    ),
    futures(
        "futures_assignment_programs",
        &["futures", "assignment-programs"],
        "/assignmentprogram/current",
        "trading.get_assignmentprogram_current.synthetic.json",
    ),
    futures(
        "futures_fee_schedule_volumes",
        &["futures", "fee-schedule-volumes"],
        "/feeschedules/volumes",
        "trading.get_feeschedules_volumes.json",
    ),
    futures(
        "futures_subaccounts",
        &["futures", "subaccounts"],
        "/subaccounts",
        "trading.get_subaccounts.json",
    ),
    futures(
        "futures_subaccount_status",
        &["futures", "subaccount-status", "abc123"],
        "/subaccount/abc123/trading-enabled",
        "trading.get_subaccount_trading-enabled.synthetic.json",
    ),
    futures(
        "futures_set_subaccount_status",
        &["futures", "set-subaccount-status", "abc123", "false"],
        "/subaccount/abc123/trading-enabled",
        "trading.put_subaccount_trading-enabled.synthetic.json",
    ),
    futures(
        "futures_order_status",
        &[
            "futures",
            "order-status",
            "2ce038ae-c144-4de7-a0f1-82f7f4fca864",
        ],
        "/orders/status",
        "trading.post_orders_status.synthetic.json",
    ),
    futures(
        "futures_order_buy",
        &[
            "futures",
            "order",
            "buy",
            "PF_XBTUSD",
            "1",
            "--type",
            "limit",
            "--price",
            "50000",
        ],
        "/sendorder",
        "trading.post_sendorder.json",
    ),
    futures(
        "futures_order_sell",
        &[
            "futures",
            "order",
            "sell",
            "PF_XBTUSD",
            "1",
            "--type",
            "limit",
            "--price",
            "50000",
        ],
        "/sendorder",
        "trading.post_sendorder.json",
    ),
    futures(
        "futures_edit_order",
        &[
            "futures",
            "edit-order",
            "--order-id",
            "abc123",
            "--price",
            "52000",
        ],
        "/editorder",
        "trading.post_editorder.json",
    ),
    futures(
        "futures_cancel",
        &["futures", "cancel", "--order-id", "abc123"],
        "/cancelorder",
        "trading.post_cancelorder.json",
    ),
    futures(
        "futures_cancel_all",
        &["futures", "cancel-all", "--yes"],
        "/cancelallorders",
        "trading.post_cancelallorders.json",
    ),
    futures(
        "futures_cancel_after",
        &["futures", "cancel-after", "120"],
        "/cancelallordersafter",
        "trading.post_cancelallordersafter.json",
    ),
    futures(
        "futures_batch_order",
        &[
            "futures",
            "batch-order",
            r#"{"batchOrder":[{"order":"send","order_tag":"1","orderType":"lmt","symbol":"PF_XBTUSD","side":"buy","size":1,"limitPrice":50000}]}"#,
        ],
        "/batchorder",
        "trading.post_batchorder.json",
    ),
    futures(
        "futures_transfer",
        &["futures", "transfer", "1000", "USD"],
        "/withdrawal",
        "trading.post_withdrawal.json",
    ),
    futures(
        "futures_wallet_transfer",
        &["futures", "wallet-transfer", "main", "flex", "USD", "100"],
        "/transfer",
        "trading.post_transfer.synthetic.json",
    ),
    futures_history(
        "futures_history_executions",
        &["futures", "history-executions"],
        "executions",
        "history.get_executions.synthetic.json",
    ),
    futures_history(
        "futures_history_orders",
        &["futures", "history-orders"],
        "orders",
        "history.get_orders.synthetic.json",
    ),
    futures_history(
        "futures_history_triggers",
        &["futures", "history-triggers"],
        "triggers",
        "history.get_triggers.synthetic.json",
    ),
    futures_history(
        "futures_account_log_csv",
        &["futures", "history-account-log-csv"],
        "accountlogcsv",
        "history.get_accountlogcsv.synthetic.csv",
    ),
];

/// A command answered by the given routes, private paths included.
const fn public(
    name: &'static str,
    argv: &'static [&'static str],
    routes: &'static [Route],
) -> Case {
    Case {
        name,
        argv,
        answers: Answers::Public(routes),
    }
}

/// A command answered by one Futures trading endpoint.
const fn futures(
    name: &'static str,
    argv: &'static [&'static str],
    path: &'static str,
    fixture: &'static str,
) -> Case {
    Case {
        name,
        argv,
        answers: Answers::Futures { path, fixture },
    }
}

/// A command answered by one Futures history endpoint, named without its API
/// prefix.
const fn futures_history(
    name: &'static str,
    argv: &'static [&'static str],
    endpoint: &'static str,
    fixture: &'static str,
) -> Case {
    Case {
        name,
        argv,
        answers: Answers::History { endpoint, fixture },
    }
}

/// A command answered by one private endpoint and its captured fixture, both
/// named by the endpoint (`Earn/Allocate` → `spot/Earn_Allocate.json`).
const fn private(
    name: &'static str,
    argv: &'static [&'static str],
    endpoint: &'static str,
) -> Case {
    Case {
        name,
        argv,
        answers: Answers::Private(endpoint),
    }
}

async fn mount(server: &MockServer, route: &Route) {
    mount_at(server, route.path, route.query, route.fixture).await;
}

#[tokio::test]
async fn every_rest_command_keeps_its_published_output() {
    for case in CASES {
        let server = MockServer::start().await;
        match case.answers {
            Answers::Public(routes) => {
                for route in routes {
                    mount(&server, route).await;
                }
            }
            Answers::Private(endpoint) => mount_private(&server, endpoint).await,
            Answers::Futures { path, fixture } => {
                mount_at(&server, path, None, &format!("futures/{fixture}")).await;
            }
            Answers::History { endpoint, fixture } => {
                let at = format!("/api/history/v3/{endpoint}");
                mount_at(&server, &at, None, &format!("futures/{fixture}")).await;
            }
        }
        let ctx = venue_ctx(server.uri(), "test-api-key");
        let command = parse(case.argv);
        let tool = kraken_contract::tool::ToolName::from(command.classification().path);
        let output = super::execute_command(&ctx, command)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let tool = tool.to_string();
        let entry = kraken_contract::tool::Surface::shared().get(&tool).unwrap();
        if entry.output_schema.is_some() {
            let reply = super::execute_command(
                &ctx.for_tool_server(crate::LocalFiles::Refused),
                parse(case.argv),
            )
            .await
            .unwrap_or_else(|e| panic!("{tool}: {e}"));
            assert_output_schema(&tool, &reply.data);
        }
        snapshot(case.name, output);
    }
}

#[tokio::test]
async fn futures_batch_input_forms_sign_the_same_venue_request() {
    let server = MockServer::start().await;
    mount_at(
        &server,
        "/batchorder",
        None,
        "futures/trading.post_batchorder.json",
    )
    .await;
    let ctx = venue_ctx(server.uri(), "test-api-key");
    let array = r#"[{"order":"send","order_tag":"1","orderType":"lmt","symbol":"PF_XBTUSD","side":"buy","size":1,"limitPrice":50000}]"#;
    let envelope = format!(r#"{{"batchOrder":{array}}}"#);
    let files = tempfile::tempdir().unwrap();
    for (name, input) in [("array", array), ("envelope", &envelope)] {
        let file = files.path().join(name);
        std::fs::write(&file, input).unwrap();
        for arg in [input.to_owned(), format!("@{}", file.display())] {
            super::execute_command(&ctx, parse(&["futures", "batch-order", &arg]))
                .await
                .unwrap();
        }
    }
    // Some Windows editors start a UTF-8 file with a byte order mark.
    let marked = files.path().join("marked");
    std::fs::write(&marked, format!("\u{feff}{envelope}")).unwrap();
    let arg = format!("@{}", marked.display());
    super::execute_command(&ctx, parse(&["futures", "batch-order", &arg]))
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 5);
    for request in requests {
        let form: Vec<_> = url::form_urlencoded::parse(&request.body).collect();
        assert_eq!(form, [("json".into(), envelope.as_str().into())]);
    }
}

#[tokio::test]
async fn a_refused_futures_batch_signs_nothing() {
    let server = MockServer::start().await;
    let ctx = venue_ctx(server.uri(), "test-api-key");
    for invalid in [
        r#"{"batchOrders":[]}"#,
        r#"[{"order":"cancel","order_id":"abc","orderId":"typo"}]"#,
        "[]",
        r#"{"batchOrder":[]}"#,
        r#"[{"order":"send","order_tag":"1","orderType":"trailing_stop","symbol":"PF_XBTUSD",
            "side":"sell","size":1,"trailingStopMaxDeviation":60,
            "trailingStopDeviationUnit":"PERCENT"}]"#,
        r#"[{"order":"edit","order_id":"abc","trailingStopMaxDeviation":0.05,
            "trailingStopDeviationUnit":"PERCENT"}]"#,
    ] {
        let error = super::execute_command(&ctx, parse(&["futures", "batch-order", invalid]))
            .await
            .unwrap_err();
        assert_eq!(error.to_json_envelope()["error"], "validation");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_tool_call_naming_a_local_file_reads_nothing_and_sends_nothing() {
    let server = MockServer::start().await;
    let ctx = venue_ctx(server.uri(), "test-api-key").for_tool_server(crate::LocalFiles::Refused);
    let files = tempfile::tempdir().unwrap();
    let file = files.path().join("orders.json");
    std::fs::write(&file, "[]").unwrap();
    let path = file.display().to_string();
    let at_path = format!("@{path}");
    for argv in [
        &["futures", "batch-order", &at_path][..],
        &["futures", "paper", "batch-order", &at_path],
        &["order", "batch", &path, "--pair", "BTC/USD", "--validate"],
    ] {
        let error = super::execute_command(&ctx, parse(argv)).await.unwrap_err();
        assert_eq!(error.to_json_envelope()["error"], "validation", "{argv:?}");
        assert!(error.to_string().contains("--allow-local-files"), "{error}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

fn strip_iso_fields(value: &mut serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
    match value {
        serde_json::Value::Object(fields) => fields.retain(|key, value| {
            if key.ends_with("_iso") {
                let timestamp = value.as_str().unwrap();
                assert!(timestamp.ends_with('Z'), "{key}: {timestamp}");
                chrono::DateTime::parse_from_rfc3339(timestamp).unwrap();
                found.insert(key.clone());
                false
            } else {
                strip_iso_fields(value, found);
                true
            }
        }),
        serde_json::Value::Array(rows) => {
            for row in rows {
                strip_iso_fields(row, found);
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn iso_reads_preserve_every_unix_field_and_match_the_published_schemas() {
    use wiremock::{Mock, ResponseTemplate, matchers::path};

    let reads: &[(&str, &[&str])] = &[
        (
            "open_orders",
            &["expiretm_iso", "opentm_iso", "starttm_iso"],
        ),
        ("closed_orders", &["closetm_iso", "opentm_iso"]),
        ("query_orders", &["closetm_iso", "opentm_iso"]),
        ("trades_history", &["time_iso"]),
        ("query_trades", &["time_iso"]),
        ("positions", &["rollovertm_iso", "time_iso"]),
        ("positions_consolidated", &[]),
        ("ledgers", &["time_iso"]),
        ("query_ledgers", &["time_iso"]),
        ("trades", &["time_iso"]),
        ("spreads", &["last_iso", "time_iso"]),
    ];
    for &(name, expected) in reads {
        let case = CASES.iter().find(|case| case.name == name).unwrap();
        let server = MockServer::start().await;
        match case.answers {
            Answers::Private(endpoint) => {
                let mut body = fixture(&format!("{endpoint}.json"));
                // Captured pages omit the opaque cursor; exercise it alongside a nonzero total.
                if matches!(
                    endpoint,
                    "OpenOrders" | "ClosedOrders" | "TradesHistory" | "Ledgers"
                ) {
                    body["result"]["cursor"] = json!({"next": "opaque:00042"});
                    if endpoint != "OpenOrders" {
                        body["result"]["count"] = json!(137);
                    }
                }
                if endpoint == "OpenOrders" {
                    let scheduled = &mut body["result"]["open"]["OQCLML-BW3P3-BUCMWZ"];
                    scheduled["starttm"] = json!(1_688_667_000);
                    scheduled["expiretm"] = json!(1_688_670_000);
                }
                Mock::given(path(format!("/0/private/{endpoint}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(body))
                    .mount(&server)
                    .await;
            }
            Answers::Public(routes) => {
                for route in routes {
                    mount(&server, route).await;
                }
            }
            _ => unreachable!("timestamped reads use Spot fixtures"),
        }
        let ctx =
            venue_ctx(server.uri(), "test-api-key").for_tool_server(crate::LocalFiles::Refused);
        let unix = super::execute_command(&ctx, parse(case.argv))
            .await
            .unwrap();
        let argv = [case.argv, &["--time-format", "iso8601"]].concat();
        let mut iso = super::execute_command(&ctx, parse(&argv)).await.unwrap();
        if matches!(name, "open_orders" | "closed_orders" | "query_orders") {
            assert_output_schema(&format!("kraken_{name}"), &iso.data);
        }
        assert!(!iso.rows.is_empty(), "{name}");
        for row in &iso.rows {
            assert_eq!(row.len(), iso.headers.len(), "{name}");
        }
        insta::assert_snapshot!(
            format!("{name}_iso_table"),
            json_text(json!({"headers": iso.headers, "rows": iso.rows}))
        );
        let mut found = std::collections::BTreeSet::new();
        strip_iso_fields(&mut iso.data, &mut found);
        assert_eq!(
            found.iter().map(String::as_str).collect::<Vec<_>>(),
            expected,
            "{name}"
        );
        assert_eq!(iso.data, unix.data, "{name}");
    }
}

#[tokio::test]
async fn order_time_views_keep_raw_values_and_mcp_publishes_l3_nanoseconds_as_text() {
    let server = MockServer::start().await;
    mount_private(&server, "OpenOrders").await;
    mount_private(&server, "Level3").await;
    let mut ctx = venue_ctx(server.uri(), "test-api-key");
    for frontend in [
        kraken_attribution::FrontEnd::Cli,
        kraken_attribution::FrontEnd::Mcp(None),
    ] {
        let mcp = matches!(frontend, kraken_attribution::FrontEnd::Mcp(_));
        ctx.front_end = frontend;
        let orders =
            super::execute_command(&ctx, parse(&["open-orders", "--time-format", "iso8601"]))
                .await
                .unwrap();
        let order = &orders.data["open"]["OQCLML-BW3P3-BUCMWZ"];
        assert_eq!(order["order_id"], "OQCLML-BW3P3-BUCMWZ");
        assert_eq!(order["order_type"], order["descr"]["ordertype"]);
        assert_eq!(orders.headers.len(), orders.rows[0].len());
        assert!(orders.headers.iter().any(|name| name == "Type"));
        assert_eq!(order["opentm"], "1688666559.8974");
        assert_eq!(order["opentm_iso"], "2023-07-06T18:02:39.8974Z");
        assert_eq!(order["starttm"], "0");
        assert!(order.get("starttm_iso").is_none());
        assert!(order.get("closetm_iso").is_none());
        let book = super::execute_command(&ctx, parse(&["orderbook-l3", "BTC/USD"]))
            .await
            .unwrap();
        let ts = &book.data["bids"][0]["timestamp"];
        if mcp {
            assert_eq!(ts, "1765622008594292000");
        } else {
            assert_eq!(ts.as_u64(), Some(1_765_622_008_594_292_000));
        }
    }
}

#[tokio::test]
async fn a_spot_batch_identifies_only_the_orders_that_were_placed() {
    use wiremock::{Mock, ResponseTemplate, matchers::path};
    let server = MockServer::start().await;
    let mut mixed = fixture("AddOrderBatch.json");
    mixed["result"]["orders"][1] = json!({"error": "EOrder:Insufficient funds"});
    Mock::given(path("/0/private/AddOrderBatch"))
        .respond_with(ResponseTemplate::new(200).set_body_json(mixed))
        .mount(&server)
        .await;
    let root = tempfile::tempdir().unwrap();
    let batch = root.path().join("orders.json");
    std::fs::write(&batch, r#"[{"ordertype":"limit","type":"buy","volume":"0.803","price":"28300"},
                              {"ordertype":"limit","type":"sell","volume":"0.105","price":"36000"}]"#).unwrap();
    let ctx = venue_ctx(server.uri(), "test-api-key");
    let cmd = parse(&[
        "order",
        "batch",
        batch.to_str().unwrap(),
        "--pair",
        "XBTUSD",
    ]);
    let output = super::execute_command(&ctx, cmd).await.unwrap();
    assert_output_schema("kraken_order_batch", &output.data);
    snapshot("order_batch", output);
}

fn snapshot(name: &str, output: crate::output::CommandOutput) {
    let mut data = output.data;
    // `fees` stamps the read time; pin everything else.
    if let Some(as_of) = data.get_mut("as_of") {
        *as_of = json!("[as_of]");
    }
    let footer: Vec<String> = output
        .footer
        .into_iter()
        .map(|line| match line.strip_prefix("As of ") {
            Some(_) => "As of [as_of]".to_owned(),
            None => line,
        })
        .collect();
    let published = json!({
        "data": data,
        "headers": output.headers,
        "rows": output.rows,
        "footer": footer,
    });
    insta::assert_snapshot!(name, json_text(published));
}

/// serde_json's own text: insta's JSON writer cannot print the exact numbers
/// `arbitrary_precision` keeps.
fn json_text(value: impl serde::Serialize) -> String {
    serde_json::to_string_pretty(&value).unwrap()
}
