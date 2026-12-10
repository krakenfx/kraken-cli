//! The `kraken ws` command surface and dispatch.
//!
//! The surface mirrors the two families of the WS v2 protocol, as two
//! clap-flattened sub-enums: a `ChannelCommand` converts into the
//! `WsSubscription` it streams on the
//! shared [`StreamClient`](kraken_ws::StreamClient) ([`stream`]); a
//! `MethodCommand` converts into its typed params and runs as a one-shot
//! request over its own socket ([`request`]). [`execute`] routes between the
//! two; a newly added command must join a family — and thereby pick its driver
//! — to compile.
//!
//! Each variant carries a same-named args struct, and the CLI→wire boundary is
//! that struct's `From`/`TryFrom` impl: infallible for the channels (clap's
//! typed fields already pin the per-flag bounds), fallible for the methods that
//! carry cross-field rules clap cannot express (mutually-exclusive quantities,
//! batch-size and timeout bounds, required identifiers) — enforced before any
//! socket opens.
//!
//! Request ids: without `--req-id`, a subscribe frame carries none and a
//! one-shot method uses 1, safe because a `kraken ws` process runs exactly one
//! request on its own socket.

use crate::{
    cli::AppContext,
    errors::{ErrorCategory, KrakenError, Result},
    output::summary::Summarize,
    sink::{self, AckEcho, stdout::StdoutSink},
    stream::StreamPlan,
};
use itertools::Itertools;
use kraken_contract::ws::{MethodCommand, WsCommand};
use kraken_core::{
    AddOrderParams, AmendOrderParams, BatchAddParams, BatchCancelParams,
    CancelAllOrdersAfterParams, CancelAllParams, CancelOrderParams, PingParams, Request,
    WsSubscription,
};
use std::num::NonZeroU64;

mod channels;

/// Entry point for `kraken ws`: route each family to its driver. `req_id` is
/// the global `--req-id` override.
pub(crate) async fn execute(
    cmd: WsCommand,
    req_id: Option<NonZeroU64>,
    ctx: &AppContext,
) -> Result<()> {
    match cmd {
        WsCommand::Channel(channel) => stream(channel.into(), req_id, ctx).await,
        WsCommand::Method(method) => request(method, req_id, ctx).await,
    }
}

// === Drivers and shared rules ===

/// Drive one subscription on the shared streaming client, rendering frames to
/// stdout.
async fn stream(sub: WsSubscription, req_id: Option<NonZeroU64>, ctx: &AppContext) -> Result<()> {
    let plan = StreamPlan {
        subscriptions: vec![sub],
        req_id,
        ..StreamPlan::default()
    };
    let stdout = StdoutSink::new(ctx.format);
    match req_id {
        Some(req_id) => crate::stream::run(plan, AckEcho::new(stdout, req_id), ctx).await,
        None => crate::stream::run(plan, stdout, ctx).await,
    }
}

/// One arm per method: each params type names its own `Response` and
/// [`Request`] is not dyn-compatible, so [`run_method`] monomorphises per arm.
async fn request(
    method: MethodCommand,
    req_id: Option<NonZeroU64>,
    ctx: &AppContext,
) -> Result<()> {
    match method {
        MethodCommand::AddOrder(args) => {
            run_method(AddOrderParams::try_from(args)?, req_id, ctx).await
        }
        MethodCommand::AmendOrder(args) => {
            run_method(AmendOrderParams::try_from(args)?, req_id, ctx).await
        }
        MethodCommand::CancelOrder(args) => {
            run_method(CancelOrderParams::try_from(args)?, req_id, ctx).await
        }
        MethodCommand::CancelAll(_) => run_method(CancelAllParams {}, req_id, ctx).await,
        MethodCommand::CancelAfter(args) => {
            run_method(CancelAllOrdersAfterParams::try_from(args)?, req_id, ctx).await
        }
        MethodCommand::BatchAdd(args) => {
            run_method(BatchAddParams::try_from(args)?, req_id, ctx).await
        }
        MethodCommand::BatchCancel(args) => {
            run_method(BatchCancelParams::try_from(args)?, req_id, ctx).await
        }
        MethodCommand::Ping(_) => run_method(PingParams {}, req_id, ctx).await,
    }
}

/// Submit one typed request over its own socket and render every correlated
/// reply.
async fn run_method<P: Request + Send + Sync + 'static>(
    params: P,
    req_id: Option<NonZeroU64>,
    ctx: &AppContext,
) -> Result<()>
where
    P::Response: Summarize,
{
    let fmt = ctx.format;
    let expected = params.expected_replies().get();
    let batch = ctx
        .venues
        .spot_requests()
        .send(params, req_id.unwrap_or(NonZeroU64::MIN))
        .await?;

    // A truncated batch arrives as `Ok` with its stop reason, so an early close
    // surfaces as a shortfall against `expected`, never as silent success.
    let received = batch.outcomes.len();
    let mut failures: Vec<kraken_core::Error> = Vec::new();
    for outcome in batch.outcomes {
        match (outcome, req_id) {
            // A caller who chose the id correlates by it, so the line keeps it.
            (Ok(reply), Some(_)) => sink::print_correlated(fmt, &reply)?,
            (Ok(reply), None) => sink::print_result(fmt, P::METHOD, &reply.result)?,
            (Err(e), _) => failures.push(e),
        }
    }
    if failures.is_empty() && received >= expected {
        return Ok(());
    }
    Err(batch_error::<P>(
        received,
        expected,
        failures,
        batch.stopped_short,
    ))
}

/// A lone failure returns verbatim, so a rate limit keeps its guidance; several
/// report under [`lead_failure`]. Takes wire errors because the shortfall turns
/// on `FrameRejected`, which converting first would erase.
fn batch_error<P: Request>(
    received: usize,
    expected: usize,
    mut failures: Vec<kraken_core::Error>,
    stopped_short: Option<kraken_core::Error>,
) -> KrakenError {
    // An id-less whole-frame rejection answers every id at once: the per-id replies
    // it leaves unanswered were never owed, so they are neither "missing" nor part
    // of the expected count the summary reports.
    let frame_rejected = failures
        .iter()
        .any(|f| matches!(f, kraken_core::Error::FrameRejected(_)));
    let (expected, missing) = if frame_rejected {
        (received, 0)
    } else {
        (expected, expected.saturating_sub(received))
    };
    let succeeded = received - failures.len();

    // Verbatim only when no reply is missing, as a missing id must be reported.
    if failures.len() == 1
        && missing == 0
        && let Some(failure) = failures.pop()
    {
        return failure.into();
    }

    // The stop reason is read as the wire-typed error: its un-prefixed Display goes
    // into the message (converting first would nest "WebSocket error:" twice) and
    // its typed verify-first property decides the envelope below.
    let unconfirmed_shortfall = stopped_short
        .as_ref()
        .is_some_and(kraken_core::Error::is_verify_first);
    let verify_first =
        unconfirmed_shortfall || failures.iter().any(kraken_core::Error::is_verify_first);
    // A sibling's refusal can suggest resubmitting even when the batch must be
    // checked first.
    let venue_reasons = verify_first.then(|| failures.iter().format(", ").to_string());
    let failures: Vec<KrakenError> = failures.into_iter().map(KrakenError::from).collect();
    let mut summary = format!("{}: {succeeded} of {expected} succeeded", P::METHOD);
    if !failures.is_empty() {
        let reasons = venue_reasons.unwrap_or_else(|| failures.iter().format(", ").to_string());
        summary.push_str(&format!("; {} failed ({reasons})", failures.len()));
    }
    if missing > 0 {
        summary.push_str(&format!("; {missing} received no reply"));
        if let Some(reason) = &stopped_short {
            summary.push_str(&format!(" ({reason})"));
        }
    }
    let lead = lead_failure(failures).map(Box::new);
    // An actionable lead (auth, rate limit) shapes the envelope, but the
    // verify-first verdict survives it: the outcome is unknown until checked.
    if verify_first {
        let lead = lead.filter(|lead| {
            matches!(
                lead.category(),
                ErrorCategory::RateLimit | ErrorCategory::Auth
            )
        });
        if unconfirmed_shortfall && lead.is_none() {
            // The transport's shortfall message already asks the caller to verify.
            return KrakenError::WebSocket {
                message: summary,
                verify_first: true,
            };
        }
        KrakenError::Unconfirmed(Box::new(KrakenError::PartialBatch { summary, lead }))
    } else {
        KrakenError::PartialBatch { summary, lead }
    }
}

/// The most actionable failure leads: an agent must back off a rate limit or
/// re-key an auth failure before a plain rejection matters. `None` when replies
/// only went missing.
fn lead_failure(failures: Vec<KrakenError>) -> Option<KrakenError> {
    failures
        .into_iter()
        .max_by_key(|failure| match failure.category() {
            ErrorCategory::RateLimit => 2,
            ErrorCategory::Auth => 1,
            // Spelled out (not `_`) so a newly added category must be ranked here
            // instead of silently joining the un-actionable tier.
            ErrorCategory::Api
            | ErrorCategory::Network
            | ErrorCategory::Validation
            | ErrorCategory::Config
            | ErrorCategory::WebSocket
            | ErrorCategory::Io
            | ErrorCategory::Timeout
            | ErrorCategory::Parse => 0,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lead_category(failures: Vec<KrakenError>) -> Option<ErrorCategory> {
        lead_failure(failures).as_ref().map(KrakenError::category)
    }

    #[test]
    fn the_lead_failure_prefers_a_rate_limit() {
        let failures = vec![
            KrakenError::Api("EOrder:Unknown order".into()),
            KrakenError::from_kraken_error("EOrder:Rate limit exceeded"),
            KrakenError::Auth("bad key".into()),
        ];
        assert_eq!(lead_category(failures), Some(ErrorCategory::RateLimit));
    }

    #[test]
    fn the_lead_failure_prefers_auth_over_a_plain_rejection() {
        let failures = vec![
            KrakenError::Api("EOrder:Unknown order".into()),
            KrakenError::Auth("bad key".into()),
        ];
        assert_eq!(lead_category(failures), Some(ErrorCategory::Auth));
    }

    /// A correlated (req_id-echoed) per-order rejection, as `into_result` types
    /// it.
    fn rejected_for<P: Request>(msg: &str) -> kraken_core::Error {
        let reply =
            serde_json::json!({"method": P::METHOD, "success": false, "req_id": 1, "error": msg});
        let reply: kraken_core::MethodResponse = serde_json::from_value(reply).unwrap();
        reply.into_result::<P>().err().unwrap()
    }

    fn rejected(msg: &str) -> kraken_core::Error {
        rejected_for::<CancelOrderParams>(msg)
    }

    /// The method a request type names, and whether its `Deadline elapsed`
    /// reply comes back unconfirmed.
    fn deadline_elapsed<P: Request>() -> (&'static str, bool) {
        let err = batch_error::<P>(
            1,
            1,
            vec![rejected_for::<P>("EService:Deadline elapsed")],
            None,
        );
        assert_eq!(err.category(), ErrorCategory::Api, "{}: {err}", P::METHOD);
        (P::METHOD, err.to_json_envelope()["verify_first"] == true)
    }

    /// Kraken's spot-errors guide: after `Deadline elapsed` an order may have
    /// been placed, so a resend could place it twice. A read placed nothing.
    #[test]
    fn a_deadline_elapsed_reply_is_unconfirmed_exactly_for_the_order_methods() {
        let unconfirmed: Vec<&str> = [
            deadline_elapsed::<AddOrderParams>(),
            deadline_elapsed::<AmendOrderParams>(),
            deadline_elapsed::<CancelOrderParams>(),
            deadline_elapsed::<CancelAllParams>(),
            deadline_elapsed::<CancelAllOrdersAfterParams>(),
            deadline_elapsed::<BatchAddParams>(),
            deadline_elapsed::<BatchCancelParams>(),
            deadline_elapsed::<PingParams>(),
        ]
        .into_iter()
        .filter_map(|(method, unconfirmed)| unconfirmed.then_some(method))
        .sorted()
        .collect();
        assert_eq!(
            unconfirmed,
            [
                "add_order",
                "amend_order",
                "batch_add",
                "batch_cancel",
                "cancel_all",
                "cancel_all_orders_after",
                "cancel_order",
            ]
        );
    }

    #[test]
    fn an_internal_error_allows_a_read_retry_and_requires_verifying_a_write() {
        let raw = "EGeneral:Internal error:5";
        let read = batch_error::<PingParams>(1, 1, vec![rejected_for::<PingParams>(raw)], None)
            .to_json_envelope();
        assert_eq!(read["retryable"], true);
        assert!(read.get("verify_first").is_none());

        let write =
            batch_error::<AddOrderParams>(1, 1, vec![rejected_for::<AddOrderParams>(raw)], None)
                .to_json_envelope();
        assert_eq!(write["verify_first"], true);
        assert!(write.get("retryable").is_none());
    }

    #[test]
    fn an_uncertain_cancel_batch_reports_the_reasons_and_only_verify_first_guidance() {
        let margin = "EOrder:Insufficient margin";
        let deadline = "EService:Deadline elapsed";
        for reasons in [[deadline, margin], [margin, deadline]] {
            let failures = reasons.map(rejected).into();
            let err = batch_error::<CancelOrderParams>(2, 2, failures, None);
            assert!(err.is_verify_first());
            assert_eq!(
                err.to_string(),
                format!(
                    "cancel_order: 0 of 2 succeeded; 2 failed ({}); the request may have executed \
                     — verify its state before retrying",
                    reasons.join(", ")
                )
            );
        }
    }

    /// A rate limit leads the envelope, yet a cancel that may have gone through
    /// still forbids a blind resend.
    #[test]
    fn a_rate_limit_lead_keeps_an_unconfirmed_batch_verify_first() {
        // A multi-id cancel is the one method that expects several replies.
        let envelope = batch_error::<CancelOrderParams>(
            3,
            3,
            vec![
                rejected("EService:Deadline elapsed"),
                rejected("EOrder:Rate limit exceeded"),
            ],
            None,
        )
        .to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit", "{envelope}");
        assert_eq!(envelope["verify_first"], true, "{envelope}");
        assert_eq!(envelope["retryable"], false, "{envelope}");
    }

    #[test]
    fn unavailable_on_an_order_method_is_a_plain_rejection() {
        let busy =
            batch_error::<AddOrderParams>(1, 1, vec![rejected("EService:Unavailable")], None);
        assert!(!busy.is_verify_first(), "{busy}");
    }

    #[test]
    fn batch_error_returns_a_lone_failure_verbatim() {
        // A single rate-limited id keeps the rich RateLimit variant (suggestion,
        // retryable, docs_url) rather than being flattened into a summary
        // string.
        let failures = vec![rejected("EOrder:Rate limit exceeded")];
        let err = batch_error::<CancelOrderParams>(3, 3, failures, None);
        assert!(matches!(err, KrakenError::RateLimit { .. }));
    }

    #[test]
    fn batch_error_returns_a_whole_frame_rejection_verbatim_despite_missing_replies() {
        // A 3-id cancel whose entire frame is rejected gets ONE id-less error reply
        // (typed `FrameRejected` by `into_result`); the two "missing" per-id replies
        // were never owed, so the precise rejection must surface — not a "2 received
        // no reply" shortfall summary.
        let failures = vec![kraken_core::Error::FrameRejected(
            kraken_core::SpotRejection::Reported("EGeneral:Invalid arguments".into()),
        )];
        let err = batch_error::<CancelOrderParams>(1, 3, failures, None);
        assert_eq!(err.category(), ErrorCategory::Api);
        assert_eq!(err.to_string(), "EGeneral:Invalid arguments");
    }

    #[test]
    fn batch_error_reports_missing_replies_alongside_a_correlated_lone_rejection() {
        // One req_id-correlated rejection plus a mid-batch disconnect is
        // count-identical to a whole-frame rejection (1 failure, 0 succeeded, 2
        // missing) — but here the missing ids were owed replies and their state
        // is unknown, so the shortfall must surface alongside the rejection,
        // never be swallowed by the verbatim shortcut.
        let failures = vec![rejected("EOrder:Unknown order")];
        let err = batch_error::<CancelOrderParams>(
            1,
            3,
            failures,
            Some(kraken_core::Error::Unacknowledged),
        );
        let message = err.to_string();
        assert!(message.contains("0 of 3 succeeded"), "got: {message}");
        assert!(message.contains("EOrder:Unknown order"), "got: {message}");
        assert!(message.contains("2 received no reply"), "got: {message}");
    }

    #[test]
    fn batch_error_summarises_mixed_outcomes_under_the_top_category() {
        let failures = vec![
            rejected("EOrder:Unknown order"),
            rejected("EOrder:Rate limit exceeded"),
        ];
        let err = batch_error::<CancelOrderParams>(
            3,
            4,
            failures,
            Some(kraken_core::Error::Unacknowledged),
        );
        // A rate limit outranks the plain rejection, so the batch routes on rate_limit
        // — not flattened to `api`.
        assert_eq!(err.category(), ErrorCategory::RateLimit);
        let message = err.to_string();
        assert!(message.contains("1 of 4 succeeded"), "got: {message}");
        assert!(message.contains("2 failed"), "got: {message}");
        assert!(message.contains("1 received no reply"), "got: {message}");
    }

    /// Every `rate_limit` envelope carries its guidance, a summary's too; the
    /// summary itself still leads the message.
    #[test]
    fn a_summary_led_by_a_rate_limit_keeps_its_guidance() {
        let failures = vec![
            rejected("EOrder:Unknown order"),
            rejected("EOrder:Rate limit exceeded"),
        ];
        let envelope = batch_error::<CancelOrderParams>(2, 2, failures, None).to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["retryable"], true);
        assert!(envelope.get("suggestion").is_some(), "{envelope}");
        assert!(
            envelope["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("cancel_order: 0 of 2 succeeded")),
            "{envelope}"
        );
    }

    #[test]
    fn batch_error_reports_a_truncated_all_success_batch_with_the_shortfalls_verdict() {
        // Every reply that arrived succeeded but the batch stopped short: an error
        // naming the shortfall, never a silent exit 0 — and the typed stop
        // reason keeps its verify-first marker instead of a bare count-derived
        // category.
        let err = batch_error::<CancelOrderParams>(
            2,
            3,
            vec![],
            Some(kraken_core::Error::Unacknowledged),
        );
        assert_eq!(err.category(), ErrorCategory::WebSocket);
        assert!(matches!(
            err,
            KrakenError::WebSocket {
                verify_first: true,
                ..
            }
        ));
        let message = err.to_string();
        assert!(message.contains("2 of 3 succeeded"), "got: {message}");
        assert!(message.contains("1 received no reply"), "got: {message}");
    }

    #[test]
    fn batch_error_without_a_stop_reason_still_reports_the_shortfall() {
        // The defensive shape (a shortfall the client typed no reason for) must still
        // fail loud under the websocket category rather than silently succeed.
        let err = batch_error::<CancelOrderParams>(2, 3, vec![], None);
        assert_eq!(err.category(), ErrorCategory::WebSocket);
        assert!(err.to_string().contains("1 received no reply"), "{err}");
    }
}
