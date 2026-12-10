use super::create;
use crate::{
    commands::{
        Execute, attribution,
        test_support::{admitted_at, fixture, mount_at, offline_ctx, parse, venue_ctx},
    },
    output::CommandOutput,
};
use chrono::{DateTime, Utc};
use kraken_workspace::WorkspaceMode;
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, method, path},
};

async fn fee_venue([maker, taker]: [&str; 2]) -> MockServer {
    let server = MockServer::start().await;
    let mut volume = fixture("TradeVolume.json");
    volume["result"]["fees_maker"]["XXBTZUSD"]["fee"] = json!(maker);
    volume["result"]["fees"]["XXBTZUSD"]["fee"] = json!(taker);
    Mock::given(method("POST"))
        .and(path("/0/private/TradeVolume"))
        .and(body_partial_json(
            json!({"pair": "BTC/USD", "fee_schedule": true}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(volume))
        .expect(1)
        .mount(&server)
        .await;
    mount_at(
        &server,
        "/0/public/AssetPairs",
        Some(("pair", "XXBTZUSD")),
        "spot/AssetPairs-fee-keys.json",
    )
    .await;
    server
}

fn assert_receipt(out: &CommandOutput, saved: &CommandOutput, [maker, taker]: [&str; 2]) {
    for data in [&out.data, &saved.data] {
        assert_eq!(data["maker_fee_rate"], maker);
        assert_eq!(data["taker_fee_rate"], taker);
    }
    let source = &out.data["fee_rates_source"];
    assert_eq!(source["pair"], "BTC/USD");
    let as_of: DateTime<Utc> = serde_json::from_value(source["as_of"].clone()).unwrap();
    let when = format!("BTC/USD at {as_of}");
    for (label, value) in [
        ("Maker fee rate", maker),
        ("Taker fee rate", taker),
        ("Fee rates from", when.as_str()),
    ] {
        assert!(
            out.rows.iter().any(|row| row.as_slice() == [label, value]),
            "missing {label} {value}"
        );
    }
}

async fn assert_fee_reads(server: &MockServer) {
    let requests = server.received_requests().await.unwrap();
    let calls: Vec<_> = requests
        .iter()
        .map(|r| {
            (
                r.method.as_str(),
                r.url.path(),
                r.headers["X-Kraken-Mode"].to_str().unwrap(),
            )
        })
        .collect();
    // The signed read identifies the real account. The public read follows the
    // paper target.
    assert_eq!(
        calls,
        [
            ("POST", "/0/private/TradeVolume", "live"),
            ("GET", "/0/public/AssetPairs", "paper")
        ]
    );
}

#[tokio::test]
async fn create_and_reset_refresh_the_persisted_account_fees() {
    for (create_cmd, reset_cmd) in [
        (
            "workspace create sim --mode paper --capital 1000",
            "workspace reset sim",
        ),
        ("paper init sim --capital 1000", "paper reset sim"),
    ] {
        let root = tempfile::tempdir().unwrap();
        create(root.path(), "live", WorkspaceMode::Live);
        for (line, ambient, percentages, fractions) in [
            (
                create_cmd,
                None,
                ["0.0345", "0.2345"],
                ["0.000345", "0.002345"],
            ),
            (
                reset_cmd,
                Some("live"),
                ["0.0678", "0.1987"],
                ["0.000678", "0.001987"],
            ),
        ] {
            let server = fee_venue(percentages).await;
            let ctx = admitted_at(
                &venue_ctx(server.uri(), "test-api-key"),
                root.path(),
                ambient,
            );
            let argv: Vec<_> = line
                .split_whitespace()
                .chain(["--fee-rates-from", "BTC/USD"])
                .collect();
            let cmd = parse(&argv);
            let ctx = attribution::for_command(&ctx, &cmd).unwrap();
            let out = cmd.execute(&ctx).await.unwrap();

            let keyless = admitted_at(&offline_ctx(Some(server.uri()), None), root.path(), None);
            let saved = parse(&["workspace", "show", "sim"])
                .execute(&keyless)
                .await
                .unwrap();
            assert_receipt(&out, &saved, fractions);
            assert_fee_reads(&server).await;
        }
    }
}
