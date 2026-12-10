use super::*;

/// An order with one fill and one linked USD fee at each timestamp.
async fn indexed_order(server: &MockServer, seconds: &[i64]) -> serde_json::Map<String, Value> {
    let mut fills = serde_json::Map::new();
    let mut debit = fixture_row("Ledgers.json", "ledger");
    debit["asset"] = json!("ZUSD");
    debit["fee"] = json!("0.01");
    for &time in seconds {
        let id = format!("F{time}");
        let ledger = format!("L{time}");
        let mut fill = fixture_row("TradesHistory.json", "trades");
        fill["ordertxid"] = json!("ORDER");
        fill["time"] = json!(time);
        fill["maker"] = json!(true);
        fill["vol"] = json!("1");
        fill["ledgers"] = json!([ledger]);
        fills.insert(id, fill);
        page(
            server,
            "Ledgers",
            json!({"start":time-1,"end":time+1}),
            json!({"ledger":{ledger:debit},"count":1}),
        )
        .await;
    }
    let mut order = fixture("QueryOrders.json")["result"]["OBCMZD-JIEE7-77TH3F"].clone();
    order["trades"] = json!(fills.keys().collect::<Vec<_>>());
    page(
        server,
        "QueryOrders",
        json!({"txid":"ORDER"}),
        json!({"ORDER":order}),
    )
    .await;
    page(server, "QueryTrades", json!({}), json!(fills)).await;
    fills
}

async fn receipt(server: &MockServer) -> Value {
    let account = venue_ctx(server.uri(), "test-api-key")
        .venues
        .spot()
        .account();
    let receipt = account
        .fees_paid(PaidSelection::Orders([TxId::new("ORDER")].into()))
        .await
        .unwrap();
    serde_json::to_value(receipt).unwrap()
}

#[tokio::test]
async fn a_large_history_count_allows_an_indexed_fill_on_the_second_page() {
    let server = MockServer::start().await;
    let fills = indexed_order(&server, &[150]).await;
    let mut other = fixture_row("TradesHistory.json", "trades");
    other["time"] = json!(150);
    let unrelated: serde_json::Map<_, _> = (0..50)
        .map(|index| (format!("OTHER{index}"), other.clone()))
        .collect();
    page(
        &server,
        "TradesHistory",
        json!({"start":149,"end":151}),
        json!({"trades":unrelated,"count":150000}),
    )
    .await;
    page(
        &server,
        "TradesHistory",
        json!({"start":149,"end":151,"ofs":50}),
        json!({"trades":fills,"count":150000}),
    )
    .await;

    let report = receipt(&server).await;
    assert_eq!(report["totals"], json!({"USD":"0.01"}));
    assert_eq!(report["orders"]["ORDER"]["maker_volume"], "1");
    assert_eq!(server.received_requests().await.unwrap().len(), 5);
}

#[tokio::test]
async fn three_distant_indexed_windows_fit_the_remaining_budget() {
    let server = MockServer::start().await;
    let seconds = [100, 200, 300];
    let mut fills = indexed_order(&server, &seconds).await;
    for time in seconds {
        let id = format!("F{time}");
        let fill = fills.remove(&id).unwrap();
        page(
            &server,
            "TradesHistory",
            json!({"start":time-1,"end":time+1}),
            json!({"trades":{id:fill},"count":1}),
        )
        .await;
    }
    let report = receipt(&server).await;
    assert_eq!(report["totals"], json!({"USD":"0.03"}));
    assert_eq!(report["orders"]["ORDER"]["maker_volume"], "3");
    assert_eq!(server.received_requests().await.unwrap().len(), 8);
}
