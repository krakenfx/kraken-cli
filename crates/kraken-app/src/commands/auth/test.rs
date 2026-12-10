use crate::{
    AppContext,
    commands::Execute,
    errors::{ErrorCategory, KrakenError, Result},
    output::CommandOutput,
};
use kraken_auth::CredentialSource;
use kraken_contract::auth::Test;

impl Execute for Test {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let source = ctx.venues.spot().source()?;
        let balances = ctx.venues.spot().account().balances().await?;
        let futures_source = check_futures_key(ctx).await?;

        let mut pairs = vec![
            ("Status".into(), "Authentication successful".to_string()),
            ("Source".into(), source.to_string()),
        ];
        let mut json = serde_json::json!({
            "status": "success",
            "source": source.to_string(),
            "balances": balances,
        });
        if let Some(futures_source) = futures_source.map(|source| source.to_string()) {
            pairs.push(("Futures Source".into(), futures_source.clone()));
            json["futures_source"] = futures_source.into();
        }
        Ok(CommandOutput::key_value(pairs, json))
    }
}

/// Signs one Futures call when a Futures key is set, so a wrong or ineligible
/// key fails here instead of on the first futures order.
async fn check_futures_key(ctx: &AppContext) -> Result<Option<CredentialSource>> {
    let source = match ctx.venues.futures().source_in_use() {
        // The flag pair also signs Spot, so it is never a Futures key.
        None | Some(CredentialSource::Flag) => return Ok(None),
        Some(source) => source,
    };
    ctx.venues
        .futures()
        .account()
        .accounts()
        .await
        .map_err(name_futures)?;
    Ok(Some(source))
}

/// Spot already passed, so the message says the Futures side failed. The
/// category and envelope fields stay.
fn name_futures(err: KrakenError) -> KrakenError {
    match err.category() {
        ErrorCategory::Auth => err.reword(|reason| {
            format!(
                "Futures API key: {reason}. A Futures key is created on Kraken Futures, separate \
                 from your Spot key."
            )
        }),
        // The Futures limiter's message already names Futures.
        ErrorCategory::RateLimit => err,
        ErrorCategory::Api
        | ErrorCategory::Network
        | ErrorCategory::Validation
        | ErrorCategory::Config
        | ErrorCategory::WebSocket
        | ErrorCategory::Io
        | ErrorCategory::Timeout
        | ErrorCategory::Parse => err.reword(|message| format!("Futures check: {message}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::test_support::{
            test_key, test_secret, venue_config, venue_ctx, venue_ctx_with_stored,
        },
        venue::VenueConfig,
    };
    use kraken_auth::{KeyPair, KeyTiers, StoredAuth, StoredKeys};
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    /// A Flag key on Spot, and the Futures key `futures` names.
    fn ctx_with_futures(server: &MockServer, futures: FuturesKey) -> AppContext {
        let mut stored = StoredAuth::default();
        let futures_key = match futures {
            FuturesKey::Env => KeyTiers {
                env: test_key("fk"),
                ..KeyTiers::default()
            },
            FuturesKey::Stored => {
                stored.set_futures(KeyPair::new("fk", test_secret()));
                KeyTiers::default()
            }
            FuturesKey::None => KeyTiers::default(),
        };
        let config = VenueConfig {
            futures_key,
            ..venue_config(Some(server.uri()), Some(test_key("k")))
        };
        venue_ctx_with_stored(config, &StoredKeys::from(stored))
    }

    enum FuturesKey {
        Env,
        Stored,
        None,
    }

    /// A venue whose Spot `Balance` call answers `reply`.
    async fn spot_venue(reply: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .mount(&server)
            .await;
        server
    }

    async fn venue_with_spot_balance() -> MockServer {
        spot_venue(json!({"error": [], "result": {"ZUSD": "1.00"}})).await
    }

    fn futures_accounts(body: serde_json::Value) -> Mock {
        Mock::given(path("/accounts")).respond_with(ResponseTemplate::new(200).set_body_json(body))
    }

    fn futures_error(code: &str) -> Mock {
        futures_accounts(json!({"result": "error", "error": code, "serverTime": "t"}))
    }

    #[tokio::test]
    async fn an_accepted_futures_key_is_reported() {
        let server = venue_with_spot_balance().await;
        futures_accounts(json!({"result": "success", "accounts": {}, "serverTime": "t"}))
            .expect(1)
            .mount(&server)
            .await;
        let ctx = ctx_with_futures(&server, FuturesKey::Env);

        let out = Test {}.execute(&ctx).await.unwrap();

        assert_eq!(out.data["futures_source"], "environment variable");
    }

    #[tokio::test]
    async fn a_rejected_futures_key_fails_naming_futures() {
        let server = venue_with_spot_balance().await;
        futures_error("authenticationError").mount(&server).await;
        let ctx = ctx_with_futures(&server, FuturesKey::Stored);

        let err = Test {}.execute(&ctx).await.unwrap_err();

        assert!(matches!(err, KrakenError::Auth(_)), "{err}");
        assert!(err.to_string().contains("Futures API key"), "{err}");
    }

    #[tokio::test]
    async fn a_futures_failure_that_is_not_auth_still_names_futures() {
        let server = venue_with_spot_balance().await;
        futures_error("someNewError").mount(&server).await;
        let ctx = ctx_with_futures(&server, FuturesKey::Env);

        let err = Test {}.execute(&ctx).await.unwrap_err();

        assert!(err.to_string().starts_with("Futures check: "), "{err}");
    }

    /// Every kind of failure names the Futures side, a timeout included.
    #[test]
    fn a_futures_timeout_names_futures() {
        let err = name_futures(KrakenError::Timeout("no reply in 30s".into()));
        assert_eq!(err.to_string(), "Timeout: Futures check: no reply in 30s");
    }

    #[tokio::test]
    async fn the_flag_pair_is_never_tried_as_a_futures_key() {
        let server = venue_with_spot_balance().await;
        futures_accounts(json!({})).expect(0).mount(&server).await;

        // `venue_ctx` gives the one flag pair to both venues, as `cli.rs` does.
        let out = Test {}
            .execute(&venue_ctx(server.uri(), "k"))
            .await
            .unwrap();

        assert!(out.data.get("futures_source").is_none());
    }

    #[tokio::test]
    async fn a_rejected_spot_key_fails_before_futures_is_called() {
        let server = spot_venue(json!({"error": ["EAPI:Invalid key"], "result": null})).await;
        futures_accounts(json!({})).expect(0).mount(&server).await;
        let ctx = ctx_with_futures(&server, FuturesKey::Env);

        let err = Test {}.execute(&ctx).await.unwrap_err();

        assert!(
            matches!(&err, KrakenError::Auth(m) if !m.contains("Futures")),
            "{err}"
        );
    }

    #[tokio::test]
    async fn without_a_futures_key_futures_is_not_called() {
        let server = venue_with_spot_balance().await;
        futures_accounts(json!({})).expect(0).mount(&server).await;

        let out = Test {}
            .execute(&ctx_with_futures(&server, FuturesKey::None))
            .await
            .unwrap();

        assert!(out.data.get("futures_source").is_none());
    }
}
