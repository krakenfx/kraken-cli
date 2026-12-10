//! Shared fixtures for in-process command tests.

use super::workspace_guard::LedgerScope;
use crate::{
    cli::{AppContext, Cli},
    telemetry::ClientIdentity,
    url_policy::{DeferredOverride, HostPolicy},
    venue::{AttributionConsent, Endpoints, OAuthSettings, TlsPolicy, VenueConfig, Venues},
};
use base64::Engine as _;
use clap::Parser;
use kraken_auth::{KeyTiers, StoredKeys, Supplied};
use kraken_contract::command::Command;
use serde_json::{Value, json};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, query_param},
};

/// A complete wire `Ticker` row quoting `ask`/`bid`; the rest is filler.
pub(crate) fn ticker_row(ask: &str, bid: &str) -> Value {
    json!({
        "a": [ask, "1", "1.000"], "b": [bid, "1", "1.000"], "c": [ask, "0.1"],
        "v": ["1", "1"], "p": [ask, ask], "t": [1, 1], "l": [bid, bid], "h": [ask, ask],
        "o": ask
    })
}

/// A complete wire `QueryOrders` row: `fields` over an open, unfilled sell.
pub(crate) fn order_row(fields: Value) -> Value {
    let mut row = json!({
        "descr": {
            "pair": "XBTUSD", "type": "sell", "ordertype": "limit", "price": "64000",
            "price2": "0", "leverage": "none", "order": "sell 0.25 XBTUSD @ limit 64000",
            "close": ""
        },
        "status": "open", "opentm": 1754550000.0, "expiretm": 0,
        "vol": "0.25", "vol_exec": "0", "cost": "0", "fee": "0", "price": "0",
        "misc": "", "oflags": ""
    });
    if let Some(fields) = fields.as_object() {
        for (key, value) in fields {
            row[key] = value.clone();
        }
    }
    row
}

/// `order buy`'s arguments for a 0.01 XBTUSD limit at 50000, nothing else set.
pub(crate) fn limit_order_args() -> kraken_contract::order::OrderRequest {
    kraken_contract::order::OrderRequest {
        pair: "XBTUSD".into(),

        r#type: "limit".into(),
        price: Some("50000".parse().expect("a price")),
        reason: None,
        price2: None,
        displayvol: None,
        trigger: None,
        leverage: None,
        reduce_only: false,
        timeinforce: None,
        start_time: None,
        expire_time: None,
        userref: None,
        cl_ord_id: None,
        oflags: None,
        stptype: None,
        close_ordertype: None,
        close_price: None,
        close_price2: None,
        deadline: None,
        validate: false,
        asset_class: None,
    }
}

/// A context with no URL overrides, flags or prompts beyond its arguments;
/// both venues share `api_url` and `key`.
pub(crate) fn offline_ctx(api_url: Option<String>, key: Option<Supplied>) -> AppContext {
    ctx_with(venue_config(api_url, key))
}

/// A context on `config`'s venues, with no URL overrides, flags or prompts.
pub(crate) fn ctx_with(config: VenueConfig) -> AppContext {
    ctx_on(venues(config))
}

fn ctx_on(venues: Venues) -> AppContext {
    AppContext {
        format: crate::output::OutputFormat::Json,
        workspace: None,
        force: false,
        no_update_check: false,
        front_end: kraken_attribution::FrontEnd::Cli,
        local_files: Default::default(),
        streaming: Default::default(),
        venues,
        supplied_keys: Default::default(),
        admitted: None,
    }
}

/// `ctx` admitted to the ledger `workspace` names under `root`, as the
/// executor admits a command.
pub(crate) fn admitted_at(ctx: &AppContext, root: &Path, workspace: Option<&str>) -> AppContext {
    AppContext {
        workspace: workspace.map(str::to_owned),
        ..ctx.clone()
    }
    .admitted(LedgerScope::resolve(Some(root.to_path_buf()), workspace))
}

/// Both venues on `api_url` with `key`, unlike `--api-url`, which moves Spot
/// only.
pub(crate) fn venue_config(api_url: Option<String>, key: Option<Supplied>) -> VenueConfig {
    let tiers = KeyTiers {
        flag: key.unwrap_or_default(),
        ..KeyTiers::default()
    };
    let production = || DeferredOverride::new(None, HostPolicy::KrakenOnly);
    VenueConfig {
        tls: TlsPolicy::Verified,
        hosts: HostPolicy::KrakenOnly,
        endpoints: Endpoints {
            spot_rest: api_url.clone(),
            futures_rest: api_url,
            streams: Default::default(),
        },
        oauth: OAuthSettings {
            client_id: None,
            authorize_url: production(),
        },
        feedback: production(),
        spot_key: tiers.clone(),
        futures_key: tiers,
        otp: None,
        consent: AttributionConsent::Granted,
        reconnect_base: None,
    }
}

/// `config`'s venues, reading no stored key.
pub(crate) fn venues(config: VenueConfig) -> Venues {
    venues_with_stored(config, &StoredKeys::default())
}

/// `config`'s venues over `stored` keys, touching no file.
pub(crate) fn venues_with_stored(config: VenueConfig, stored: &StoredKeys) -> Venues {
    Venues::resolve(config, test_identity(), stored).expect("venues build offline")
}

/// An identity that reads no env var and creates no instance id file.
pub(crate) fn test_identity() -> ClientIdentity {
    ClientIdentity::new("direct", "00000000-0000-4000-8000-000000000000")
}

/// The test key pair, as `--api-key`/`--api-secret` supply it.
pub(crate) fn test_key(api_key: &str) -> Supplied {
    Supplied {
        key: Some(api_key.to_owned().into()),
        secret: Some(test_secret().into()),
    }
}

/// A secret the request signer can decode.
pub(crate) fn test_secret() -> String {
    base64::engine::general_purpose::STANDARD.encode(b"test_secret_key_bytes_32_chars!!")
}

/// A context whose Spot and Futures engines both point at a mock venue, with
/// credentials for each. In-process because the binary refuses plain-http URLs.
pub(crate) fn venue_ctx(api_url: String, api_key: &str) -> AppContext {
    venue_ctx_with(venue_config(Some(api_url), Some(test_key(api_key))))
}

pub(crate) fn venue_ctx_with(config: VenueConfig) -> AppContext {
    venue_ctx_with_stored(config, &StoredKeys::default())
}

pub(crate) fn venue_ctx_with_stored(config: VenueConfig, stored: &StoredKeys) -> AppContext {
    AppContext {
        force: true,
        ..ctx_on(venues_with_stored(config, stored))
    }
}

/// The REST client's captured venue payloads.
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../kraken-rest/fixtures");

/// A captured Spot reply from `kraken-rest/fixtures/spot`.
pub(crate) fn fixture(name: &str) -> serde_json::Value {
    let file = format!("{FIXTURES}/spot/{name}");
    let text = std::fs::read_to_string(&file).unwrap_or_else(|err| panic!("{file}: {err}"));
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("{file}: {err}"))
}

/// A venue whose account holds `usd` and nothing else.
pub(crate) async fn mount_balance(server: &MockServer, usd: &str) {
    Mock::given(method("POST"))
        .and(path("/0/private/Balance"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": [],
            "result": { "ZUSD": usd }
        })))
        .mount(server)
        .await;
}

/// A venue answering every `QueryOrders` with `rows`, keyed by txid.
pub(crate) async fn mount_query_orders(server: &MockServer, rows: Value) {
    Mock::given(method("POST"))
        .and(path("/0/private/QueryOrders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": [], "result": rows
        })))
        .mount(server)
        .await;
}

pub(crate) async fn mount_private(server: &MockServer, endpoint: &str) {
    let fixture = format!("spot/{}.json", endpoint.replace('/', "_"));
    mount_at(server, &format!("/0/private/{endpoint}"), None, &fixture).await;
}

pub(crate) async fn mount_at(
    server: &MockServer,
    at: &str,
    query: Option<(&str, &str)>,
    fixture: &str,
) {
    let body = std::fs::read_to_string(format!("{FIXTURES}/{fixture}"))
        .unwrap_or_else(|e| panic!("fixture {fixture}: {e}"));
    let mock = Mock::given(path(at));
    let mock = match query {
        Some((key, value)) => mock.and(query_param(key, value)),
        None => mock,
    };
    let content_type = if fixture.ends_with(".csv") {
        "text/csv"
    } else {
        "application/json"
    };
    mock.respond_with(ResponseTemplate::new(200).set_body_raw(body, content_type))
        .mount(server)
        .await;
}

/// The command an argv parses to, through the binary's own parser.
pub(crate) fn parse(argv: &[&str]) -> Command {
    let cli = Cli::try_parse_from(std::iter::once("kraken").chain(argv.iter().copied()))
        .unwrap_or_else(|e| panic!("{argv:?} does not parse: {e}"));
    cli.command
        .unwrap_or_else(|| panic!("{argv:?} names no command"))
}

/// The same generated output schema the MCP server advertises to clients.
pub(crate) fn output_schema(tool: &str) -> Value {
    let entry = kraken_contract::tool::Surface::shared().get(tool).unwrap();
    let schema = entry
        .output_schema
        .as_ref()
        .unwrap_or_else(|| panic!("{tool} has no output schema"));
    Value::Object(schema.clone())
}

pub(crate) fn assert_output_schema(tool: &str, data: &Value) {
    jsonschema::validate(&output_schema(tool), data)
        .unwrap_or_else(|error| panic!("{tool} at {}: {error}", error.instance_path()));
}

pub(crate) fn resting_spot_order() -> kraken_paper::spot::PaperOrder {
    use kraken_core::OrderSide;
    use kraken_paper::spot::{PaperOrder, PaperOrderType};
    use rust_decimal_macros::dec;
    PaperOrder {
        id: "PAPER-00001".into(),
        pair: "BTCUSD".into(),
        base: "BTC".into(),
        quote: "USD".into(),
        side: OrderSide::Buy,
        volume: dec!(0.01),
        price: dec!(60000),
        order_type: PaperOrderType::Limit,
        reserved_asset: "USD".into(),
        reserved_amount: dec!(601.56),
        created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
    }
}

/// A paper workspace's manifest.
pub(crate) fn paper_manifest() -> kraken_workspace::WorkspaceManifest {
    kraken_workspace::WorkspaceManifest {
        workspace_version: "1".into(),
        cli_version: "0".into(),
        name: "sandbox".into(),
        capital: rust_decimal::Decimal::from(10_000),
        currency: "USD".into(),
        mode: kraken_workspace::WorkspaceMode::Paper,
        fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
        slippage_rate: rust_decimal::Decimal::ZERO,
        allowed_pairs: None,
        created_at: chrono::Utc::now(),
    }
}

/// A granted BTC/USD ticker subscription, as Kraken acknowledges it.
pub(crate) fn granted_ack(req_id: Option<u64>) -> kraken_core::MethodResponse {
    serde_json::from_value(json!({
        "method": "subscribe", "req_id": req_id, "success": true,
        "result": {"channel": "ticker", "snapshot": true, "symbol": "BTC/USD"},
        "time_in": "2026-12-03T06:40:01.386413Z", "time_out": "2026-12-03T06:40:01.386425Z"
    }))
    .unwrap()
}

/// A writer shared with the test that reads what was written to it.
#[derive(Clone, Default)]
pub(crate) struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for SharedBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `run`'s output and every event it logged on this thread, as the JSON lines
/// `--log-format json` writes. A real stderr write bypasses it.
pub(crate) async fn logged<T>(run: impl Future<Output = T>) -> (T, Vec<Value>) {
    let buffer = SharedBuffer::default();
    let sink = buffer.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || sink.clone())
        .finish();
    let output = {
        let _logging = tracing::subscriber::set_default(subscriber);
        run.await
    };
    let events = buffer
        .text()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (output, events)
}
