use crate::commands::{
    Execute as _,
    test_support::{
        admitted_at, assert_output_schema, fixture, mount_at, mount_private, offline_ctx, parse,
        venue_ctx,
    },
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

async fn mount_prices(server: &MockServer) {
    let pair = &fixture("AssetPairs-fee-keys.json")["result"]["XXBTZUSD"];
    Mock::given(path("/0/public/AssetPairs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": [], "result": { "XXBTZUSD": pair }
        })))
        .mount(server)
        .await;
    for (path, file) in [
        ("/0/public/Assets", "spot/Assets-ZUSD.json"),
        ("/0/public/Ticker", "spot/Ticker-fee-key.json"),
    ] {
        mount_at(server, path, None, file).await;
    }
}

fn decimal(value: &Value) -> Decimal {
    serde_json::from_value(value.clone()).unwrap()
}

#[tokio::test]
async fn an_implicit_limit_submits_the_quoted_ask_and_volume() {
    let server = MockServer::start().await;
    mount_prices(&server).await;
    mount_at(
        &server,
        "/0/private/TradeVolume",
        None,
        "spot/TradeVolume-schedules.json",
    )
    .await;
    mount_private(&server, "AddOrder").await;
    let root = tempfile::tempdir().unwrap();
    let ctx = admitted_at(&venue_ctx(server.uri(), "test-key"), root.path(), None);
    let quote = parse(&["fees", "BTC/USD", "--spend", "50"])
        .execute(&ctx)
        .await
        .unwrap();
    assert_output_schema("kraken_fees", &quote.data);
    let receipt = parse(&["order", "buy", "BTC/USD", "--spend", "50"])
        .execute(&ctx)
        .await
        .unwrap();
    assert_eq!(receipt.data["cost"], quote.data["cost"]);
    assert_eq!(decimal(&quote.data["cost"]["price"]), dec!(63203.7));
    let requests = server.received_requests().await.unwrap();
    let mut orders = requests
        .iter()
        .filter(|r| r.url.path() == "/0/private/AddOrder");
    let body: Value = serde_json::from_slice(&orders.next().unwrap().body).unwrap();
    assert!(orders.next().is_none());
    assert_eq!(body["ordertype"], "limit");
    assert_eq!(decimal(&body["price"]), dec!(63203.7));
    assert_eq!(decimal(&body["volume"]), decimal(&quote.data["volume"]));
}

#[tokio::test]
async fn paper_preview_and_fill_use_the_slipped_market_price() {
    let server = MockServer::start().await;
    mount_prices(&server).await;
    let root = tempfile::tempdir().unwrap();
    let venue = offline_ctx(Some(server.uri()), None);
    let account = admitted_at(&venue, root.path(), None);
    parse(&[
        "paper",
        "init",
        "sim",
        "--fee-rate",
        "0.008",
        "--slippage-rate",
        "0.02",
    ])
    .execute(&account)
    .await
    .unwrap();
    let ctx = admitted_at(&venue, root.path(), Some("sim"));
    let quote = parse(&["fees", "BTC/USD", "--spend", "50"])
        .execute(&ctx)
        .await
        .unwrap();
    assert_output_schema("kraken_fees", &quote.data);
    assert!(
        quote
            .rows
            .iter()
            .any(|row| row.first().is_some_and(|label| label == "Buy volume"))
    );
    let receipt = parse(&[
        "order", "buy", "BTC/USD", "--spend", "50", "--type", "market",
    ])
    .execute(&ctx)
    .await
    .unwrap();
    assert_eq!(receipt.data["status"], "filled");
    assert_eq!(receipt.data["cost"], quote.data["cost"]);
    assert_eq!(decimal(&receipt.data["price"]), dec!(63203.7) * dec!(1.02));
    assert_eq!(
        decimal(&quote.data["cost"]["price"]),
        decimal(&receipt.data["price"])
    );
    assert_eq!(
        decimal(&receipt.data["volume"]),
        decimal(&quote.data["volume"])
    );
    assert!(decimal(&receipt.data["cost"]["total_if_taker"]) <= dec!(50));
}

#[tokio::test]
async fn incompatible_spend_options_make_no_venue_request() {
    let server = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let ctx = admitted_at(&venue_ctx(server.uri(), "test-key"), root.path(), None);
    for flags in [
        ["--oflags", "viqc"],
        ["--oflags", "fcib"],
        ["--leverage", "2"],
        ["--oflags", "post"],
        ["--price", "+1%"],
        ["--price", "0"],
        ["--asset-class", "forex"],
    ] {
        let args = [&["order", "buy", "BTC/USD", "--spend", "50"][..], &flags].concat();
        let error = parse(&args).execute(&ctx).await.unwrap_err();
        assert_eq!(error.to_json_envelope()["error"], "validation", "{flags:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
