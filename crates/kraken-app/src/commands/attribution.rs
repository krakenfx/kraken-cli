//! Each admitted command's requests carry its attribution, and each admission
//! is one invocation.

use super::domain_bridge::attribution_mode;
use crate::cli::AppContext;
use kraken_attribution::{Attribution, InvocationId};
use kraken_contract::command::Command;
use kraken_workspace::WorkspaceMode;
use uuid::Uuid;

/// `ctx` for one run of `command`, its requests attributed to it; `None` when
/// the user opted out.
pub(crate) fn for_command(ctx: &AppContext, command: &Command) -> Option<AppContext> {
    // The venues refuse the headers too.
    if ctx.venues.attribution().is_opted_out() {
        return None;
    }
    let invocation = InvocationId::from(Uuid::new_v4());
    let leaf = Attribution::new(command.classification(), ctx.front_end.clone(), invocation);
    Some(ctx.attributed(in_scope(ctx, leaf)))
}

/// `ctx` for a command that addresses an account by name; `None` when its
/// requests carry no attribution.
pub(crate) fn acting_on(ctx: &AppContext, account: WorkspaceMode) -> Option<AppContext> {
    let attribution = ctx
        .venues
        .attribution()
        .admitted()?
        .clone()
        .acting_on(attribution_mode(account));
    Some(ctx.attributed(attribution))
}

/// `ctx`'s attribution in the mode of the ledger `ctx` was admitted to, for a
/// command composed in another scope (`playground`, `recipe run`).
pub(crate) fn in_admitted_scope(ctx: &AppContext) -> AppContext {
    match ctx.venues.attribution().admitted().cloned() {
        Some(attribution) => ctx.attributed(in_scope(ctx, attribution)),
        None => ctx.clone(),
    }
}

/// `attribution` with the mode the admitted ledger gives it.
fn in_scope(ctx: &AppContext, attribution: Attribution) -> Attribution {
    if !attribution.follows_workspace() {
        // A fixed mode resolves the same in every workspace.
        return attribution.in_workspace(None);
    }
    match ctx.ledger() {
        Ok(ledger) => attribution.in_workspace(
            ledger
                .workspace()
                .map(|workspace| attribution_mode(workspace.mode())),
        ),
        // The gate needs the ledger only for commands it may refuse, so an
        // unreadable one reaches here; the command reports it if it cares.
        Err(error) => {
            tracing::debug!(%error, "requests name no mode: workspace unreadable");
            attribution.in_unknown_workspace()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::{
            Execute, execute_command,
            test_support::{
                admitted_at, mount_at, mount_private, parse, test_key, venue_config, venue_ctx,
                venue_ctx_with,
            },
        },
        venue::{AttributionConsent, VenueConfig},
    };
    use kraken_attribution::McpClient;
    use wiremock::{MockServer, Request};

    async fn venue() -> MockServer {
        let server = MockServer::start().await;
        mount_at(&server, "/0/public/Time", None, "spot/Time.json").await;
        mount_at(
            &server,
            "/0/public/SystemStatus",
            None,
            "spot/SystemStatus.json",
        )
        .await;
        mount_at(
            &server,
            "/0/public/AssetPairs",
            None,
            "spot/AssetPairs.json",
        )
        .await;
        mount_at(&server, "/0/public/Ticker", None, "spot/Ticker.json").await;
        mount_private(&server, "Balance").await;
        server
    }

    fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
        request
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
    }

    async fn sent(server: &MockServer, name: &str) -> Vec<Option<String>> {
        let requests = server.received_requests().await.unwrap();
        requests
            .iter()
            .map(|r| header(r, name).map(str::to_owned))
            .collect()
    }

    /// `ctx` admitted to the real account for `argv`, its requests attributed.
    fn admitted(ctx: &AppContext, argv: &[&str]) -> AppContext {
        let ctx = admitted_at(ctx, &std::env::temp_dir(), None);
        for_command(&ctx, &parse(argv)).unwrap()
    }

    // `ticker` resolves the pair before it quotes it.
    #[tokio::test]
    async fn every_request_of_one_command_carries_one_invocation() {
        let server = venue().await;
        let ctx = venue_ctx(server.uri(), "test-api-key");

        execute_command(&ctx, parse(&["ticker", "BTCUSD"]))
            .await
            .unwrap();

        let ids = sent(&server, "x-kraken-invocation-id").await;
        assert!(ids.len() > 1, "{ids:?}");
        assert!(
            ids.iter().all(|id| id.is_some() && *id == ids[0]),
            "{ids:?}"
        );
    }

    // A long-lived shell or tool server runs every command on one context.
    #[tokio::test]
    async fn consecutive_commands_on_one_context_each_send_their_own() {
        let server = venue().await;
        let ctx = venue_ctx(server.uri(), "test-api-key");

        for argv in [["server-time"], ["status"]] {
            execute_command(&ctx, parse(&argv)).await.unwrap();
        }

        let commands = sent(&server, "x-kraken-command").await;
        assert_eq!(
            commands,
            [
                Some("kraken_server_time".to_owned()),
                Some("kraken_status".to_owned())
            ]
        );
        let ids = sent(&server, "x-kraken-invocation-id").await;
        assert_ne!(ids[0], ids[1]);
    }

    // The futures venue moves to the attributed handles on its own path.
    #[tokio::test]
    async fn a_futures_request_carries_the_attribution() {
        let server = MockServer::start().await;
        mount_at(
            &server,
            "/instruments",
            None,
            "futures/trading.get_instruments.json",
        )
        .await;
        let ctx = venue_ctx(server.uri(), "test-api-key");

        execute_command(&ctx, parse(&["futures", "instruments"]))
            .await
            .unwrap();

        assert_eq!(
            sent(&server, "x-kraken-product").await,
            [Some("futures".to_owned())]
        );
        let ids = sent(&server, "x-kraken-invocation-id").await;
        assert!(ids[0].is_some(), "{ids:?}");
    }

    #[tokio::test]
    async fn a_shell_line_names_the_shell() {
        let server = venue().await;
        let ctx = venue_ctx(server.uri(), "test-api-key").for_shell();

        execute_command(&ctx, parse(&["status"])).await.unwrap();

        assert_eq!(
            sent(&server, "x-kraken-front-end").await,
            [Some("shell".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_tool_call_names_its_client() {
        let server = venue().await;
        let client = McpClient::try_from("claude-code").unwrap();
        let ctx = venue_ctx(server.uri(), "test-api-key").for_tool_call(Some(client));

        execute_command(&ctx, parse(&["status"])).await.unwrap();

        assert_eq!(
            sent(&server, "x-kraken-front-end").await,
            [Some("mcp".to_owned())]
        );
        assert_eq!(
            sent(&server, "x-kraken-mcp-client").await,
            [Some("claude-code".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_signed_request_is_live_while_the_command_acts_on_paper() {
        let server = venue().await;
        let ctx = venue_ctx(server.uri(), "test-api-key");
        let ctx = acting_on(&admitted(&ctx, &["balance"]), WorkspaceMode::Paper).unwrap();

        parse(&["balance"]).execute(&ctx).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(header(&requests[0], "x-kraken-mode"), Some("live"));
    }

    #[tokio::test]
    async fn acting_on_another_account_changes_what_unsigned_requests_name() {
        let server = venue().await;
        let ctx = venue_ctx(server.uri(), "test-api-key");
        let ctx = acting_on(&admitted(&ctx, &["server-time"]), WorkspaceMode::Paper).unwrap();

        parse(&["server-time"]).execute(&ctx).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(header(&requests[0], "x-kraken-mode"), Some("paper"));
    }

    // `recipe run --real-account` leaves its paper workspace this way.
    #[test]
    fn rescoping_to_the_real_account_names_it_live() {
        let ctx = venue_ctx("https://127.0.0.1:9".into(), "test-api-key");
        let ctx = acting_on(
            &admitted(&ctx, &["recipe", "run", "btc"]),
            WorkspaceMode::Paper,
        )
        .unwrap();

        let rescoped = in_admitted_scope(&admitted_at(
            &ctx.rescoped(None),
            &std::env::temp_dir(),
            None,
        ));

        let mode = ("X-Kraken-Mode".to_owned(), "live".to_owned());
        assert!(rescoped.venues.attribution_headers().contains(&mode));
    }

    // Attribution re-signs the venue's key on a new handle.
    #[tokio::test]
    async fn an_attributed_private_call_still_sends_the_otp() {
        let server = venue().await;
        let ctx = venue_ctx_with(VenueConfig {
            otp: Some("123456".to_owned().into()),
            ..venue_config(Some(server.uri()), Some(test_key("test-api-key")))
        });

        execute_command(&ctx, parse(&["balance"])).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert!(String::from_utf8_lossy(&requests[0].body).contains("\"otp\":\"123456\""));
    }

    #[tokio::test]
    async fn an_opted_out_context_sends_no_attribution() {
        let server = venue().await;
        let ctx = venue_ctx_with(VenueConfig {
            consent: AttributionConsent::OptedOut,
            ..venue_config(Some(server.uri()), Some(test_key("test-api-key")))
        });

        execute_command(&ctx, parse(&["server-time"]))
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(header(&requests[0], "x-kraken-command"), None);
    }

    #[test]
    fn opted_out_venues_stay_unattributed_whoever_attributes_them() {
        let ctx = venue_ctx_with(VenueConfig {
            consent: AttributionConsent::OptedOut,
            ..venue_config(Some("https://127.0.0.1:9".into()), None)
        });
        let attribution = Attribution::new(
            parse(&["balance"]).classification(),
            ctx.front_end.clone(),
            InvocationId::from(Uuid::new_v4()),
        );
        assert!(
            ctx.attributed(attribution)
                .venues
                .attribution_headers()
                .is_empty()
        );
    }
}
