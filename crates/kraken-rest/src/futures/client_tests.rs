//! The Futures client end to end against a mock exchange.

use super::{
    BatchInstructionStatus, Endpoint, FuturesRest, PathSegment, Private, Reply,
    account::{
        AccountsQuery, FillsQuery, OpenOrdersQuery, RestingOrderType, SetLeveragePreference,
    },
    history::{AccountLogCsv, ExecutionsQuery, OrderEventsQuery, TriggerEventsQuery},
    market::{TickerQuery, Tickers, TickersQuery},
    trading::{
        BatchOrder, CancelOrder, EditOrder, FuturesOrderKind, FuturesOrderRef, OrdersStatusQuery,
        SendOrder,
    },
};
use crate::{RestError, auth::test_auth, test_venue::silent_venue, transport::Transport};
use kraken_core::OrderSide;
use rust_decimal_macros::dec;
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header_exists, method, path, query_param},
};

fn client(root: impl Into<String>) -> FuturesRest {
    FuturesRest::new(Transport::for_tests(), Some(root.into()))
}

fn limit_buy() -> SendOrder {
    SendOrder {
        symbol: "PF_XBTUSD".into(),
        side: OrderSide::Buy,
        size: dec!(1),
        kind: FuturesOrderKind::Limit { price: dec!(50000) },
        cli_ord_id: None,
        reduce_only: false,
    }
}

fn success(body: serde_json::Value) -> ResponseTemplate {
    let mut reply = json!({"result": "success", "serverTime": "2026-10-20T12:00:00.000Z"});
    for (key, value) in body.as_object().unwrap() {
        reply[key] = value.clone();
    }
    ResponseTemplate::new(200).set_body_json(reply)
}

#[test]
fn the_history_root_sits_beside_the_trading_root() {
    let futures = client("https://futures.kraken.com/derivatives/api/v3");
    assert_eq!(
        futures.history_root,
        "https://futures.kraken.com/api/history/v3"
    );
    let local = client("http://127.0.0.1:9");
    assert_eq!(local.history_root, "http://127.0.0.1:9/api/history/v3");
}

#[tokio::test]
async fn an_order_is_a_signed_form_post_sent_once_after_a_server_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/sendorder"))
        .and(header_exists("APIKey"))
        .and(header_exists("Nonce"))
        .and(header_exists("Authent"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let err = client(server.uri())
        .authenticate(test_auth())
        .sign(&limit_buy())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RestError::Unconfirmed(cause)
            if matches!(**cause, RestError::Status { status, .. } if status == 503)),
        "{err:?}"
    );
    let request = &server.received_requests().await.unwrap()[0];
    assert_eq!(
        std::str::from_utf8(&request.body).unwrap(),
        "orderType=lmt&symbol=PF_XBTUSD&side=buy&size=1&limitPrice=50000"
    );
}

#[tokio::test]
async fn a_get_carries_its_parameters_in_the_query() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/fills"))
        .and(query_param("lastFillTime", "2026-01-01T00:00:00Z"))
        .respond_with(success(json!({"fills": []})))
        .expect(1)
        .mount(&server)
        .await;
    let query = FillsQuery {
        last_fill_time: Some("2026-01-01T00:00:00Z".into()),
    };
    client(server.uri())
        .authenticate(test_auth())
        .sign(&query)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_path_parameter_fills_the_path() {
    let server = MockServer::start().await;
    Mock::given(path("/tickers/PF_XBTUSD"))
        .respond_with(success(json!({
            "ticker": {"symbol": "in_xbtusd", "last": 1, "lastTime": "t"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let query = TickerQuery {
        symbol: PathSegment::new("symbol", "PF_XBTUSD").unwrap(),
    };
    client(server.uri()).query(&query).await.unwrap();
}

#[tokio::test]
async fn a_history_query_reaches_the_history_api() {
    let server = MockServer::start().await;
    Mock::given(path("/api/history/v3/executions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "accountUid": "a", "len": 0, "elements": []
        })))
        .expect(1)
        .mount(&server)
        .await;
    client(server.uri())
        .authenticate(test_auth())
        .sign(&ExecutionsQuery::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_order_rejected_with_a_server_error_is_unconfirmed() {
    let server = MockServer::start().await;
    let code = "unknownError";
    Mock::given(method("POST"))
        .and(path("/sendorder"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({
            "result": "error", "error": code, "serverTime": "t"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let err = client(server.uri())
        .authenticate(test_auth())
        .sign(&limit_buy())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RestError::Unconfirmed(cause)
            if matches!(cause.as_ref(), RestError::Rejected(raw) if raw == code)),
        "{err:?}"
    );
}

#[tokio::test]
async fn an_inline_error_is_a_rejection() {
    let server = MockServer::start().await;
    Mock::given(path("/tickers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": "error", "error": "apiLimitExceeded", "serverTime": "t"
        })))
        .mount(&server)
        .await;
    let err = client(server.uri())
        .query(&TickersQuery {})
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RestError::Rejected(code) if code == "apiLimitExceeded"),
        "{err}"
    );
}

#[tokio::test]
async fn a_reply_keeps_its_outcome_and_clock() {
    let server = MockServer::start().await;
    Mock::given(path("/tickers"))
        .respond_with(success(json!({"tickers": []})))
        .mount(&server)
        .await;
    let tickers: Reply<Tickers> = client(server.uri()).query(&TickersQuery {}).await.unwrap();
    let published = serde_json::to_value(&tickers).unwrap();
    assert_eq!(published["result"], "success");
    assert_eq!(published["serverTime"], "2026-10-20T12:00:00.000Z");
}

#[tokio::test]
async fn an_order_that_times_out_is_sent_once() {
    let (base_url, received) = silent_venue().await;
    client(base_url)
        .authenticate(test_auth())
        .sign(&limit_buy())
        .await
        .expect_err("the venue never answers");
    assert_eq!(
        received.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a resend would place a second order"
    );
}

#[tokio::test]
async fn a_read_retries_a_server_error_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(path("/accounts"))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path("/accounts"))
        .respond_with(success(json!({"accounts": {}})))
        .mount(&server)
        .await;
    client(server.uri())
        .authenticate(test_auth())
        .sign(&AccountsQuery {})
        .await
        .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// A throttled reply is final: resending it would only dig the hole deeper.
#[tokio::test]
async fn a_rejection_with_an_error_status_is_never_resent() {
    let server = MockServer::start().await;
    Mock::given(path("/accounts"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "result": "error", "error": "apiLimitExceeded", "serverTime": "t"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let err = client(server.uri())
        .authenticate(test_auth())
        .sign(&AccountsQuery {})
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RestError::Rejected(code) if code == "apiLimitExceeded"),
        "{err}"
    );
}

#[tokio::test]
async fn a_setter_retries_a_server_error() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/leveragepreferences"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/leveragepreferences"))
        .respond_with(success(json!({})))
        .mount(&server)
        .await;
    let request = SetLeveragePreference {
        symbol: "PF_XBTUSD".into(),
        max_leverage: Some(dec!(5)),
    };
    client(server.uri())
        .authenticate(test_auth())
        .sign(&request)
        .await
        .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// Bad bytes in the export are a data problem, never an auth one.
#[tokio::test]
async fn a_csv_that_is_not_utf8_is_not_text() {
    let server = MockServer::start().await;
    Mock::given(path("/api/history/v3/accountlogcsv"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'a', 0xff, b'\n']))
        .mount(&server)
        .await;
    let err = client(server.uri())
        .authenticate(test_auth())
        .download(&AccountLogCsv::default())
        .await
        .unwrap_err();
    assert!(matches!(err, RestError::NotText { .. }), "{err:?}");
}

/// A read Kraken takes as a POST is resent like any other read.
#[tokio::test]
async fn an_order_status_lookup_retries_a_server_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/orders/status"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/orders/status"))
        .respond_with(success(json!({"orders": []})))
        .mount(&server)
        .await;
    let query = OrdersStatusQuery {
        order_ids: vec!["o1".to_owned()],
    };
    client(server.uri())
        .authenticate(test_auth())
        .sign(&query)
        .await
        .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// `request` answered at `route` with `reply`, through the signed client.
async fn answered<E: Endpoint<Access = Private>>(
    route: &str,
    reply: serde_json::Value,
    request: &E,
) -> Result<E::Response, RestError> {
    let server = MockServer::start().await;
    Mock::given(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply))
        .mount(&server)
        .await;
    client(server.uri())
        .authenticate(test_auth())
        .sign(request)
        .await
}

/// `reply` decoded as `E`'s response publishes exactly as Kraken sent it.
async fn assert_republished<E>(route: &str, reply: serde_json::Value, request: &E)
where
    E: Endpoint<Access = Private>,
    E::Response: serde::Serialize,
{
    let decoded = answered(route, reply.clone(), request)
        .await
        .unwrap_or_else(|e| panic!("{route}: {e}"));
    assert_eq!(serde_json::to_value(&decoded).unwrap(), reply);
}

/// Regression: these replies exited 0 with `"result": "success"` even
/// though nothing was placed, edited or cancelled.
#[tokio::test]
async fn an_order_entry_refused_by_its_status_is_a_final_rejection() {
    let at = "2026-11-17T11:45:50.656Z";
    let sent = answered(
        "/sendorder",
        json!({"result": "success", "serverTime": at, "sendStatus": {
            "order_id": "a33f24c0-1a09-4f68-8b40-5ebcf33bc1a2", "status": "postWouldExecute",
            "receivedTime": at, "orderEvents": []
        }}),
        &limit_buy(),
    )
    .await;
    let edited = answered(
        "/editorder",
        json!({"result": "success", "serverTime": at, "editStatus": {
            "status": "orderForEditNotFound", "orderId": "00000000-0000-0000-0000-000000000000",
            "receivedTime": at, "orderEvents": []
        }}),
        &EditOrder {
            order: FuturesOrderRef::OrderId("00000000-0000-0000-0000-000000000000".into()),
            size: None,
            limit_price: Some(dec!(50001)),
            stop_price: None,
        },
    )
    .await;
    let cancelled = answered(
        "/cancelorder",
        json!({"result": "success", "serverTime": at, "cancelStatus": {
            "status": "notFound", "order_id": "a33f242d-44ad-4459-8925-bdfadc973469",
            "receivedTime": at, "orderEvents": []
        }}),
        &CancelOrder::OrderId("a33f242d-44ad-4459-8925-bdfadc973469".into()),
    )
    .await;
    for (outcome, status) in [
        (sent.map(drop), "postWouldExecute"),
        (edited.map(drop), "orderForEditNotFound"),
        (cancelled.map(drop), "notFound"),
    ] {
        assert!(
            matches!(&outcome, Err(RestError::Rejected(code)) if code == status),
            "{status}: {outcome:?}"
        );
    }
}

/// Regression: one open trailing stop failed the whole list's decode.
#[tokio::test]
async fn an_open_trailing_stop_decodes() {
    let reply = json!({"result": "success", "serverTime": "2026-11-17T11:48:40.000Z", "openOrders": [{
        "order_id": "a33f25c2-58f1-45b8-a259-2448c37cdad0", "symbol": "PF_XBTUSD", "side": "sell",
        "orderType": "trailing_stop", "stopPrice": 61217.0, "unfilledSize": 0.0001,
        "receivedTime": "2026-11-17T11:48:37.608Z", "status": "untouched", "filledSize": 0,
        "reduceOnly": false, "triggerSignal": "mark", "lastUpdateTime": "2026-11-17T11:48:37.608Z"
    }]});
    let open = answered("/openorders", reply.clone(), &OpenOrdersQuery {})
        .await
        .unwrap();
    assert_eq!(
        open.body.open_orders[0].order_type,
        RestingOrderType::TrailingStop
    );
    let mut published = reply;
    published["openOrders"][0]["order_type"] = json!("trailing-stop");
    assert_eq!(serde_json::to_value(&open).unwrap(), published);
}

/// Regression: Kraken refuses to move a trailing stop's trigger price with a
/// status the edit vocabulary lacked, so the refusal failed to decode.
#[tokio::test]
async fn a_refused_trailing_stop_edit_is_a_final_rejection() {
    let reply: serde_json::Value = serde_json::from_slice(
        &crate::test_venue::fixture_reply(
            "futures",
            "trading.post_editorder.trailing_stop_refused.json",
        )
        .body,
    )
    .unwrap();
    let edit = EditOrder {
        order: FuturesOrderRef::OrderId("a33f52ed-a7ae-45a9-9417-c8ab5e99fe1d".into()),
        size: None,
        limit_price: None,
        stop_price: Some(dec!(60000)),
    };
    let outcome = answered("/editorder", reply, &edit).await;
    assert!(
        matches!(&outcome, Err(RestError::Rejected(code)) if code == "cannotEditTriggerPriceOfTrailingStop"),
        "{outcome:?}"
    );
}

/// Regression: a row status missing from the batch list lost every executed
/// row's receipt to a parse error.
#[tokio::test]
async fn a_batch_keeps_its_executed_rows_beside_a_not_found_one() {
    let reply = json!({"result": "success", "serverTime": "2026-11-17T12:04:31.308Z", "batchStatus": [
        {"status": "cancelled", "order_id": "a33f2b70-0955-4e92-b01e-51c79d8128d7",
         "cliOrdId": "qa-fut-dup", "dateTimeReceived": "2026-11-17T12:04:31.308Z", "orderEvents": []},
        {"status": "notFound", "order_id": "00000000-0000-0000-0000-000000000000",
         "dateTimeReceived": "2026-11-17T12:04:31.308Z", "orderEvents": []}
    ]});
    let batch = BatchOrder {
        instructions: serde_json::from_value(json!([
            {"order": "cancel", "cliOrdId": "qa-fut-dup"},
            {"order": "cancel", "order_id": "00000000-0000-0000-0000-000000000000"}
        ]))
        .unwrap(),
    };
    let placed = answered("/batchorder", reply, &batch).await.unwrap();
    let rows = &placed.body.batch_status;
    assert_eq!(rows[0].status, BatchInstructionStatus::Cancelled);
    assert_eq!(
        rows[0].order_id.as_deref(),
        Some("a33f2b70-0955-4e92-b01e-51c79d8128d7")
    );
    assert_eq!(rows[1].status, BatchInstructionStatus::NotFound);
}

/// Regression: several ids went as one comma-joined value, which Kraken
/// refused as a UUID string too large.
#[tokio::test]
async fn an_order_status_lookup_names_each_order_once() {
    let query = OrdersStatusQuery {
        order_ids: vec!["id-1".to_owned(), "id-2".to_owned()],
    };
    let server = MockServer::start().await;
    let fixture =
        crate::test_venue::fixture_reply("futures", "trading.post_orders_status.synthetic.json");
    let mut reply: serde_json::Value = serde_json::from_slice(&fixture.body).unwrap();
    let row = &reply["orders"][0];
    reply["orders"] = query
        .order_ids
        .iter()
        .map(|id| {
            let mut status = row.clone();
            status["order"]["orderId"] = json!(id);
            status
        })
        .collect();
    Mock::given(path("/orders/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply))
        .mount(&server)
        .await;
    let response = client(server.uri())
        .authenticate(test_auth())
        .sign(&query)
        .await
        .unwrap();
    let output = serde_json::to_value(response).unwrap();
    for (index, id) in query.order_ids.iter().enumerate() {
        let row = &output["orders"][index];
        assert_eq!(row["order_id"], id.as_str());
        assert_eq!(row["order"]["orderId"], row["order_id"]);
    }
    let request = &server.received_requests().await.unwrap()[0];
    assert_eq!(
        std::str::from_utf8(&request.body).unwrap(),
        "orderIds=id-1&orderIds=id-2"
    );
}

/// A history order fixture with `fields` merged into its payload.
fn history_record(fields: serde_json::Value) -> serde_json::Value {
    let mut record = json!({
        "uid": "a33f2547-2915-4f09-ba94-cdb4447f7ffe",
        "accountUid": "5c726eb8-0000-4000-8000-000000000000", "tradeable": "PF_XBTUSD",
        "direction": "Buy", "quantity": "0.0001", "filled": "0",
        "timestamp": 1_794_915_237_664_i64, "limitPrice": "50000", "orderType": "Limit",
        "clientId": "qa-fut-l1b", "reduceOnly": false,
        "lastUpdateTimestamp": 1_794_915_237_664_i64
    });
    for (key, value) in fields.as_object().unwrap() {
        record[key] = value.clone();
    }
    record
}

fn history_page(event: serde_json::Value) -> serde_json::Value {
    json!({"accountUid": "5c726eb8-0000-4000-8000-000000000000", "len": 1, "elements": [
        {"uid": "e1", "timestamp": 1_794_915_238_331_i64, "event": event}
    ]})
}

/// Regression: a rejected edit records the quantity it left alone as `""`,
/// and from then on `history-orders` never decoded again.
#[tokio::test]
async fn a_rejected_edit_in_the_order_history_decodes() {
    let event = json!({"OrderEditRejected": {
        "oldOrder": history_record(json!({})),
        "attemptedOrder": history_record(json!({"quantity": "", "limitPrice": "50000.5"})),
        "orderError": "INVALID_PRICE"
    }});
    assert_republished(
        "/api/history/v3/orders",
        history_page(event),
        &OrderEventsQuery::default(),
    )
    .await;
}

/// Regression: a stop without a limit price records it as `""`, and Kraken
/// leaves out the offsets a trigger does not use.
#[tokio::test]
async fn a_stop_in_the_trigger_history_decodes() {
    let trigger = |trigger_price: &str| {
        let mut trigger = history_record(json!({
            "direction": "Sell", "limitPrice": "", "orderType": "Stop", "clientId": "qa-fut-s1",
            "accountId": 42,
            "triggerOptions": {
                "triggerPrice": trigger_price, "triggerSignal": "MarkPrice", "triggerSide": "Below"
            }
        }));
        trigger.as_object_mut().unwrap().remove("filled");
        trigger
    };
    let event = json!({"OrderTriggerUpdated": {
        "oldOrderTrigger": trigger("50000"), "newOrderTrigger": trigger("49000"),
        "reason": "EDITED_BY_USER"
    }});
    assert_republished(
        "/api/history/v3/triggers",
        history_page(event),
        &TriggerEventsQuery::default(),
    )
    .await;
}
