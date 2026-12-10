//! The feed client driven through the scripted transport: no socket, paused
//! time wherever a delay is involved.

use super::{
    ChallengeSigner, FeedClient, FeedConfig, FeedError, FeedEvent, FeedEvents, FeedName,
    RECONNECT_POLICY, SigningFailed, Subscription, connection::PING_INTERVAL,
};
use crate::{
    ReconnectPolicy,
    mock_transport::{MockTransport, wait_until},
    transport::ConnEvent,
};
use futures_util::StreamExt;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

fn ticker() -> Subscription {
    Subscription::Public {
        feed: FeedName::Ticker,
        products: vec!["PF_XBTUSD".into(), "PF_ETHUSD".into()],
    }
}

fn fills() -> Subscription {
    Subscription::Private {
        feed: FeedName::Fills,
        signer: Arc::new(RecordingSigner::default()),
    }
}

/// Signs `challenge` as `signed:<challenge>`, recording what it was asked.
#[derive(Default)]
struct RecordingSigner {
    challenges: Mutex<Vec<String>>,
}

impl ChallengeSigner for RecordingSigner {
    fn api_key(&self) -> &str {
        "api-key"
    }

    fn sign(&self, challenge: &str) -> Result<String, SigningFailed> {
        self.challenges.lock().unwrap().push(challenge.to_owned());
        Ok(format!("signed:{challenge}"))
    }
}

/// A feed over `transport`, its connection already running.
fn feed(
    transport: &MockTransport,
    subscription: Subscription,
    policy: ReconnectPolicy,
) -> (FeedClient, FeedEvents) {
    let (client, events, connection) =
        FeedClient::detached(transport.clone(), subscription, policy);
    tokio::spawn(connection.run());
    (client, events)
}

fn push(transport: &MockTransport, nth: usize, frame: &str) {
    transport
        .reader(nth)
        .send(ConnEvent::Frame(frame.into()))
        .expect("the connection is reading");
}

async fn failure(events: &mut FeedEvents) -> FeedError {
    while let Some(event) = events.next().await {
        if let FeedEvent::Failed(error) = event {
            return error;
        }
    }
    panic!("the feed ended without a failure");
}

/// Waits out every delay at once, so a give-up needs no virtual minutes.
const IMPATIENT: ReconnectPolicy = ReconnectPolicy {
    initial: Duration::from_millis(1),
    max: Duration::from_millis(1),
    jitter_max: Duration::ZERO,
    ..RECONNECT_POLICY
};

#[tokio::test]
async fn the_public_subscribe_is_the_documented_frame() {
    let transport = MockTransport::new();
    let (_client, _events) = feed(&transport, ticker(), RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    assert_eq!(
        transport.sent(),
        [r#"{"event":"subscribe","feed":"ticker","product_ids":["PF_XBTUSD","PF_ETHUSD"]}"#]
    );
}

#[tokio::test]
async fn a_public_subscribe_without_products_names_none() {
    let transport = MockTransport::new();
    let everything = Subscription::Public {
        feed: FeedName::Ticker,
        products: Vec::new(),
    };
    let (_client, _events) = feed(&transport, everything, RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    assert_eq!(
        transport.sent(),
        [r#"{"event":"subscribe","feed":"ticker"}"#]
    );
}

#[tokio::test]
async fn the_private_feed_signs_the_challenge_through_the_port() {
    let transport = MockTransport::new();
    let signer = Arc::new(RecordingSigner::default());
    let fills = Subscription::Private {
        feed: FeedName::Fills,
        signer: signer.clone(),
    };
    let (_client, _events) = feed(&transport, fills, RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    push(&transport, 0, r#"{"event":"info","version":1}"#);
    push(&transport, 0, r#"{"event":"challenge","message":"c-123"}"#);
    wait_until(|| transport.sent().len() == 2).await;

    assert_eq!(*signer.challenges.lock().unwrap(), ["c-123"]);
    assert_eq!(
        transport.sent(),
        [
            r#"{"event":"challenge","api_key":"api-key"}"#,
            r#"{"event":"subscribe","feed":"fills","api_key":"api-key","original_challenge":"c-123","signed_challenge":"signed:c-123"}"#,
        ]
    );
}

#[tokio::test]
async fn control_replies_are_consumed_and_data_passes_verbatim() {
    let transport = MockTransport::new();
    let (_client, mut events) = feed(&transport, ticker(), RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    for frame in [
        r#"{"event":"info","version":1}"#,
        r#"{"event":"subscribed","feed":"ticker"}"#,
        r#"{"feed":"ticker","product_id":"PF_XBTUSD","bid":50000.5}"#,
        r#"{"event":"pong"}"#,
        "not json",
        r#"{"feed":"ticker","product_id":"PF_ETHUSD","bid":3000}"#,
    ] {
        push(&transport, 0, frame);
    }

    let mut seen = Vec::new();
    while seen.len() < 4 {
        seen.push(events.next().await.expect("the feed is live"));
    }
    assert!(matches!(seen[0], FeedEvent::Connected), "{seen:?}");
    let FeedEvent::Frame(first) = &seen[1] else {
        panic!("{seen:?}");
    };
    assert_eq!(
        serde_json::to_string(first).unwrap(),
        r#"{"feed":"ticker","product_id":"PF_XBTUSD","bid":50000.5}"#
    );
    assert!(matches!(seen[2], FeedEvent::ParseFailure), "{seen:?}");
    assert!(matches!(&seen[3], FeedEvent::Frame(frame) if frame.feed() == Some("ticker")));
}

#[tokio::test]
async fn a_venue_error_event_ends_the_feed() {
    let transport = MockTransport::new();
    let (_client, mut events) = feed(&transport, ticker(), RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    push(
        &transport,
        0,
        r#"{"event":"error","message":"Invalid product id"}"#,
    );

    let error = failure(&mut events).await;
    assert_eq!(error.to_string(), "Futures WS error: Invalid product id");
    assert_eq!(transport.close_count(), 1);
    assert_eq!(transport.connect_count(), 1, "a venue error is not retried");
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_challenge_fails_at_its_timeout() {
    let transport = MockTransport::new();
    let fills = fills();
    let (_client, mut events) = feed(&transport, fills, RECONNECT_POLICY);

    let error = failure(&mut events).await;
    assert_eq!(
        error.to_string(),
        "Timed out waiting for challenge response"
    );
}

#[tokio::test(start_paused = true)]
async fn a_dead_host_gives_up_after_the_cap_with_the_last_dial_error() {
    let mut transport = MockTransport::new();
    transport.fail = true;
    let (_client, mut events) = feed(&transport, ticker(), RECONNECT_POLICY);

    let error = failure(&mut events).await;
    assert_eq!(
        error.to_string(),
        "Connection failed after 12 reconnect attempts: mock connect failure"
    );
    assert_eq!(
        transport.connect_count(),
        13,
        "the first dial plus 12 retries"
    );
}

#[tokio::test(start_paused = true)]
async fn a_socket_that_keeps_dropping_gives_up_as_lost() {
    let transport = MockTransport::new();
    let (_client, mut events) = feed(&transport, ticker(), IMPATIENT);
    for nth in 0..13 {
        wait_until(|| transport.connect_count() > nth && transport.sent().len() > nth).await;
        transport
            .reader(nth)
            .send(ConnEvent::Closed)
            .expect("the connection is reading");
    }

    let error = failure(&mut events).await;
    assert_eq!(
        error.to_string(),
        "Futures WS connection lost after 12 reconnect attempts"
    );
}

/// Never reaches a second dial inside a test: shutdown has to cut the wait.
const PATIENT: ReconnectPolicy = ReconnectPolicy {
    initial: Duration::from_secs(60),
    max: Duration::from_secs(60),
    jitter_max: Duration::ZERO,
    ..RECONNECT_POLICY
};

/// Far below any wait a shutdown-blind phase would sit out.
const SHUTDOWN_BOUND: Duration = Duration::from_secs(5);

/// Real time on purpose: paused time would also skip a sleep that ignores
/// shutdown, hiding the regression.
async fn ends_after_the_handle_drops(events: &mut FeedEvents) {
    tokio::time::timeout(SHUTDOWN_BOUND, async {
        while events.next().await.is_some() {}
    })
    .await
    .expect("the feed ends once its handle drops");
}

#[tokio::test]
async fn dropping_the_handle_during_the_backoff_ends_the_feed() {
    let transport = MockTransport::new();
    let (client, mut events) = feed(&transport, ticker(), PATIENT);
    wait_until(|| !transport.sent().is_empty()).await;
    transport
        .reader(0)
        .send(ConnEvent::Closed)
        .expect("the connection is reading");
    while !matches!(events.next().await, Some(FeedEvent::Disconnected)) {}
    drop(client);

    ends_after_the_handle_drops(&mut events).await;
    assert_eq!(transport.connect_count(), 1, "no dial after shutdown");
}

#[tokio::test]
async fn dropping_the_handle_during_a_hung_dial_ends_the_feed() {
    let mut transport = MockTransport::new();
    transport.hang = true;
    let (client, mut events) = feed(&transport, ticker(), RECONNECT_POLICY);
    wait_until(|| transport.connect_count() == 1).await;
    drop(client);

    ends_after_the_handle_drops(&mut events).await;
}

#[tokio::test]
async fn dropping_the_handle_while_awaiting_the_challenge_ends_the_feed() {
    let transport = MockTransport::new();
    let fills = fills();
    let (client, mut events) = feed(&transport, fills, RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    drop(client);

    ends_after_the_handle_drops(&mut events).await;
    assert_eq!(transport.close_count(), 1, "the socket closes");
}

/// Kraken closes a futures socket that stays silent, so a quiet feed pings.
#[tokio::test(start_paused = true)]
async fn a_quiet_feed_pings_after_the_keepalive_interval() {
    let transport = MockTransport::new();
    let (_client, _events) = feed(&transport, ticker(), RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    tokio::time::sleep(PING_INTERVAL + Duration::from_secs(1)).await;

    wait_until(|| transport.sent().len() == 2).await;
    assert_eq!(transport.sent().last().unwrap(), r#"{"event":"ping"}"#);
}

/// A stable session restores the reconnect budget, so one early drop does not
/// leave a long-lived feed a single drop away from giving up.
#[tokio::test(start_paused = true)]
async fn a_stable_session_restores_the_reconnect_budget() {
    let transport = MockTransport::new();
    let one_attempt = ReconnectPolicy {
        max_attempts: 1,
        ..IMPATIENT
    };
    let (_client, _events) = feed(&transport, ticker(), one_attempt);
    wait_until(|| !transport.sent().is_empty()).await;
    transport
        .reader(0)
        .send(ConnEvent::Closed)
        .expect("the connection is reading");
    wait_until(|| transport.connect_count() == 2 && transport.sent().len() == 2).await;
    tokio::time::sleep(one_attempt.stable_after + Duration::from_secs(1)).await;
    transport
        .reader(1)
        .send(ConnEvent::Closed)
        .expect("the connection is reading");

    wait_until(|| transport.connect_count() == 3).await;
}

#[tokio::test]
async fn dropping_the_handle_closes_the_socket() {
    let transport = MockTransport::new();
    let (client, mut events) = feed(&transport, ticker(), RECONNECT_POLICY);
    wait_until(|| !transport.sent().is_empty()).await;
    drop(client);

    while events.next().await.is_some() {}
    assert_eq!(transport.close_count(), 1);
}

/// Bug: the futures dial had no connect timeout, so a host that accepted the
/// TCP connection and never answered the WebSocket upgrade hung the command.
/// A loopback listener plays that host; nothing leaves the machine.
#[tokio::test(start_paused = true)]
async fn a_stalled_handshake_times_out() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let config = FeedConfig {
        url: format!("ws://{address}/ws/v1"),
        accept_invalid_certs: false,
        headers: Vec::new(),
    };
    let once = ReconnectPolicy {
        max_attempts: 0,
        ..RECONNECT_POLICY
    };
    let (_client, mut events) = FeedClient::connect(ticker(), &config, once);

    let error = failure(&mut events).await;
    assert_eq!(
        error.to_string(),
        "Connection failed after 0 reconnect attempts: connect attempt timed out after 10s"
    );
}
