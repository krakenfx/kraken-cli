//! Stable error taxonomy for JSON envelopes and exit handling. A domain crate's
//! failure keeps the category that crate assigns; only the transports'
//! mappings, which carry published guidance, are decided here.

pub use kraken_core::ErrorCategory;
use kraken_core::{Rejection, SpotRejection, VenueCode};
use kraken_workspace::{allocation::Refusal, receipt::CancelCount};
use serde::Serialize;

const READ_BACKOFF: &str =
    "Wait before retrying this read. If it fails again, increase the delay between attempts.";

/// One order a cancel sweep could not close, named so the caller can retry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CancelFailure {
    pub txid: String,
    pub error: String,
    /// The cancel may have executed, so check the order before resending it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub verify_first: bool,
}

/// The code and its facts, one per line, as the envelope carries them.
fn coded_lines(rejection: &Rejection) -> Vec<String> {
    let fields = flat_fields(rejection);
    let width = fields.keys().map(String::len).max().unwrap_or(0) + 1;
    fields
        .iter()
        .map(|(key, value)| {
            let label = format!("{key}:");
            format!("  {label:<width$} {}", crate::output::cell(value))
        })
        .collect()
}

/// The tag and fields of one of our tagged enums, as one JSON object.
fn flat_fields(fields: &impl Serialize) -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(fields) {
        Ok(serde_json::Value::Object(fields)) => fields,
        Ok(_) => serde_json::Map::new(),
        Err(err) => {
            tracing::warn!(error = %err, "fields left out of the error output");
            serde_json::Map::new()
        }
    }
}

/// A gate refusal's facts as aligned rows for the table-mode error render,
/// in the cancel sweep's detail style.
fn refusal_lines(refusal: &Refusal) -> Vec<String> {
    match refusal {
        Refusal::Budget {
            workspace,
            funding,
            available,
            required,
            reconciled,
            exit: _,
        } => {
            let mut lines = vec![
                "  refused:    allocation budget".to_string(),
                format!("  workspace:  {workspace}"),
                format!("  available:  {available} {funding}"),
                format!("  required:   {required} {funding}"),
            ];
            if !reconciled {
                lines.push(
                    "  note:       ledger unconfirmed by the venue; available may be stale unless \
                     the order is an exit"
                        .to_string(),
                );
            }
            lines
        }
        Refusal::OverAllocated { workspace, backing } => {
            backing_lines("backing over-allocated", workspace, backing)
        }
        Refusal::Unverified { workspace, backing } => {
            backing_lines("backing unverified", workspace, backing)
        }
        // Converted to its own error, never held as a refusal.
        Refusal::Money(_) => Vec::new(),
    }
}

fn backing_lines(
    kind: &str,
    workspace: &kraken_workspace::WorkspaceName,
    backing: &kraken_workspace::backing::Backing,
) -> Vec<String> {
    vec![
        format!("  refused:    {kind}"),
        format!("  workspace:  {workspace}"),
        format!("  allocation: {} {}", backing.allocation, backing.asset),
        format!(
            "  account:    {} {}",
            backing
                .account
                .map_or_else(|| "unread".to_string(), |held| held.to_string()),
            backing.asset
        ),
        format!(
            "  elsewhere:  {} {} claimed by other live workspaces",
            backing.allocated_elsewhere, backing.asset
        ),
    ]
}

/// The one-line summary of a mixed cancel sweep. The middle clause is dropped
/// when nothing was already gone, so the common failure keeps its old wording.
fn cancel_summary(
    cancelled: &[String],
    already_gone: &[String],
    failed: &[CancelFailure],
    totals: &Option<CancelCount>,
) -> String {
    if let Some(totals) = totals {
        return format!(
            "venue reported a cancellation count of {}; {} request(s) failed",
            totals.count,
            failed.len()
        );
    }
    let total = cancelled.len() + already_gone.len() + failed.len();
    let gone = if already_gone.is_empty() {
        String::new()
    } else {
        format!("; {} already gone at the venue", already_gone.len())
    };
    format!(
        "cancelled {}/{total} order(s){gone}; {} failed",
        cancelled.len(),
        failed.len()
    )
}

#[derive(Debug, thiserror::Error)]
pub enum KrakenError {
    #[error("{0}")]
    Api(String),

    /// A read failed temporarily and can be repeated without changing account
    /// state.
    #[error("{0}")]
    RetryableRead(String),

    #[error("Authentication failed: {0}")]
    Auth(String),

    /// A promotion evaluated but refused; the checklist rides the envelope
    /// so an agent reads what is missing instead of guessing.
    #[error("{message}")]
    NotPromotable {
        message: String,
        checklist: Box<kraken_workspace::promote::PromotionChecklist>,
    },

    /// Some orders closed at the venue and some did not. Every list rides the
    /// envelope: the cancels that succeeded are already real, and the caller
    /// needs the failures by name to retry. Fails the command so a flatten
    /// that only partly worked can never read as success.
    ///
    /// Without venue totals, `already_gone` contributes to the number of
    /// requests. With totals, the summary reports the venue’s count directly.
    #[error("{}", cancel_summary(cancelled, already_gone, failed, totals))]
    PartialCancel {
        totals: Option<CancelCount>,
        cancelled: Vec<String>,
        already_gone: Vec<String>,
        failed: Vec<CancelFailure>,
    },

    /// The venue holds no order with the transaction ID asked about. Typed
    /// apart from [`Self::Api`] because a cancel reads it as "nothing left to
    /// cancel there" — but never as proof the order did not fill: Kraken
    /// answers the same for an order that closed a moment ago.
    #[error("{0}")]
    UnknownOrder(String),

    #[error("Network error: {0}")]
    Network(String),

    #[error("{message}")]
    RateLimit {
        message: String,
        suggestion: String,
        retryable: bool,
        docs_url: String,
    },

    #[error("Validation error: {0}")]
    Validation(String),

    /// A pre-venue refusal from a live-workspace gate, structured so both
    /// output modes carry the same facts: typed envelope fields for agents,
    /// detail rows for humans, under the plain `Validation` prose.
    #[error("Validation error: {0}")]
    Refused(Box<Refusal>),

    /// A failure with a stable `code` and the facts to fix it; see
    /// [`Rejection`]. It shows the prefix of its code's category.
    #[error("{}", Self::categorized(rejection.category(), message.clone()))]
    Coded {
        message: String,
        rejection: Rejection,
    },

    #[error("Configuration error: {0}")]
    Config(String),

    /// `verify_first`: the request may have reached the exchange, so a blind
    /// retry risks a double submit — surfaced in the JSON envelope for
    /// agents.
    #[error("WebSocket error: {message}")]
    WebSocket { message: String, verify_first: bool },

    /// A REST or WS write that may have executed without proof — `verify_first`
    /// in the envelope. The cause, the failure that hid the outcome, shapes the
    /// rest of it.
    #[error("{0}; the request may have executed — verify its state before retrying")]
    Unconfirmed(Box<KrakenError>),

    /// A WS batch that did not wholly succeed: its most actionable failure
    /// shapes the envelope under the summary. With none, every shortfall is a
    /// reply that never came, which a dropped socket explains: `websocket`.
    #[error("{summary}")]
    PartialBatch {
        summary: String,
        lead: Option<Box<KrakenError>>,
    },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Background task failed: {0}")]
    Task(String),

    #[error("Timeout: {0}")]
    Timeout(String),

    #[error("Parse error: {0}")]
    Parse(String),

    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

impl KrakenError {
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::Unconfirmed(cause) => cause.category(),
            Self::PartialBatch { lead, .. } => lead
                .as_deref()
                .map_or(ErrorCategory::WebSocket, Self::category),
            Self::Auth(_) => ErrorCategory::Auth,
            Self::Network(_) => ErrorCategory::Network,
            Self::RateLimit { .. } => ErrorCategory::RateLimit,
            Self::Validation(_) | Self::Refused(_) | Self::NotPromotable { .. } => {
                ErrorCategory::Validation
            }
            Self::Config(_) => ErrorCategory::Config,
            Self::WebSocket { .. } => ErrorCategory::WebSocket,
            Self::Io(_) => ErrorCategory::Io,
            // A dead background task is a local runtime failure — routed like other in-process I/O.
            Self::Task(_) => ErrorCategory::Io,
            Self::Timeout(_) => ErrorCategory::Timeout,
            Self::Parse(_) => ErrorCategory::Parse,
            Self::Coded { rejection, .. } => rejection.category(),
            Self::Api(_)
            | Self::RetryableRead(_)
            | Self::Other(_)
            | Self::PartialCancel { .. }
            | Self::UnknownOrder(_) => ErrorCategory::Api,
        }
    }

    /// A coded failure, with what the source text leaves out appended.
    fn coded(message: String, rejection: Rejection) -> Self {
        let message = match rejection.explanation() {
            Some(explanation) => format!("{message}: {explanation}"),
            None => message,
        };
        Self::Coded { message, rejection }
    }

    /// A domain failure under the category its own crate assigns, worded by
    /// its own `Display`.
    pub(crate) fn categorized(category: ErrorCategory, message: String) -> Self {
        match category {
            ErrorCategory::Validation => Self::Validation(message),
            ErrorCategory::Config => Self::Config(message),
            ErrorCategory::Parse => Self::Parse(message),
            ErrorCategory::Io => Self::Io(std::io::Error::other(message)),
            ErrorCategory::Auth => Self::Auth(message),
            ErrorCategory::Network => Self::Network(message),
            ErrorCategory::Timeout => Self::Timeout(message),
            ErrorCategory::WebSocket => Self::websocket(message),
            ErrorCategory::Api => Self::Api(message),
            // Throttle guidance comes only from a venue code, which no domain
            // crate sees; each crate's bridge test fails if one claims it.
            ErrorCategory::RateLimit => Self::Api(message),
        }
    }

    /// The same failure — category, envelope fields, `verify_first` — with its
    /// own message passed through `reword`. A category's `Display` prefix
    /// stays outside, so added context lands after it.
    pub(crate) fn reword(self, reword: impl FnOnce(String) -> String) -> Self {
        match self {
            Self::Api(message) => Self::Api(reword(message)),
            Self::RetryableRead(message) => Self::RetryableRead(reword(message)),
            Self::Auth(reason) => Self::Auth(reword(reason)),
            Self::NotPromotable { message, checklist } => Self::NotPromotable {
                message: reword(message),
                checklist,
            },
            // A sweep's summary is counted from its order lists, and a gate
            // refusal's prose is the domain's: neither is worded.
            Self::PartialCancel { .. } | Self::Refused(_) => self,
            Self::Coded { message, rejection } => Self::Coded {
                message: reword(message),
                rejection,
            },
            Self::UnknownOrder(message) => Self::UnknownOrder(reword(message)),
            Self::Network(message) => Self::Network(reword(message)),
            Self::RateLimit {
                message,
                suggestion,
                retryable,
                docs_url,
            } => Self::RateLimit {
                message: reword(message),
                suggestion,
                retryable,
                docs_url,
            },
            Self::Validation(message) => Self::Validation(reword(message)),
            Self::Config(message) => Self::Config(reword(message)),
            Self::WebSocket {
                message,
                verify_first,
            } => Self::WebSocket {
                message: reword(message),
                verify_first,
            },
            Self::Unconfirmed(cause) => Self::Unconfirmed(Box::new(cause.reword(reword))),
            Self::PartialBatch { summary, lead } => Self::PartialBatch {
                summary: reword(summary),
                lead,
            },
            Self::Io(err) => Self::Io(std::io::Error::new(err.kind(), reword(err.to_string()))),
            Self::Task(message) => Self::Task(reword(message)),
            Self::Timeout(message) => Self::Timeout(reword(message)),
            Self::Parse(message) => Self::Parse(reword(message)),
            Self::Other(err) => {
                let message = reword(err.to_string());
                Self::Other(err.context(message))
            }
        }
    }

    /// A connection-level WebSocket failure making no claim about send phase —
    /// the constructor for every site outside the typed spot request path.
    pub(crate) fn websocket(message: impl Into<String>) -> Self {
        Self::WebSocket {
            message: message.into(),
            verify_first: false,
        }
    }

    /// The request may have reached the exchange, so a blind retry risks a
    /// double submit.
    pub(crate) fn is_verify_first(&self) -> bool {
        match self {
            Self::Unconfirmed(_) => true,
            Self::WebSocket { verify_first, .. } => *verify_first,
            Self::PartialCancel { totals, failed, .. } => {
                totals.is_some_and(|ack| ack.pending == Some(true))
                    || failed.iter().any(|f| f.verify_first)
            }
            _ => false,
        }
    }

    /// A validation error that names the flag and env var the bad value came
    /// from.
    pub(crate) fn labelled(self, label: &str) -> Self {
        let inner = match self {
            Self::Validation(message) => message,
            other => other.to_string(),
        };
        Self::Validation(format!("{label}: {inner}"))
    }

    /// The failure a Kraken error string names: a throttle, an auth refusal, an
    /// unknown order, a coded rejection, or a plain API error.
    pub(crate) fn from_kraken_error(msg: &str) -> Self {
        match VenueCode::from(msg) {
            VenueCode::RestRateLimit => Self::RateLimit {
                message: format!("Spot REST API rate limit exceeded ({msg})."),
                suggestion: "Wait 5-15 seconds before retrying. Reduce request frequency. Use \
                             WebSocket streaming instead of REST polling for real-time data. \
                             Batch order operations where possible (up to 15 per batch). Current \
                             limits depend on your account verification tier (Starter: 15 calls \
                             max / 0.33/s decay, Intermediate: 20 / 0.5/s, Pro: 20 / 1.0/s). \
                             Ledger and trade history calls cost 2 each, other calls cost 1. \
                             AddOrder and CancelOrder use a separate trading engine limiter."
                    .to_string(),
                retryable: true,
                docs_url: SPOT_REST_RATE_LIMITS_DOCS.to_string(),
            },
            VenueCode::Throttled => Self::RateLimit {
                message: format!("Too many concurrent requests ({msg})."),
                suggestion: "Reduce the number of parallel in-flight requests. This is a \
                             concurrency throttle, not a rate counter. Serialize requests or add \
                             a small delay between concurrent calls."
                    .to_string(),
                retryable: true,
                docs_url: SPOT_REST_RATE_LIMITS_DOCS.to_string(),
            },
            VenueCode::TradingRateLimit => Self::RateLimit {
                message: format!("Trading engine rate limit exceeded ({msg})."),
                suggestion: "The matching engine has per-pair rate limits separate from the REST \
                             API. Cancelling orders within 5 seconds costs +8 per order. Amending \
                             within 5 seconds costs +3. Let orders rest longer before cancelling \
                             or amending. Use batch orders to reduce per-order cost. Thresholds: \
                             Starter 60, Intermediate 125, Pro 180 per pair."
                    .to_string(),
                retryable: true,
                docs_url: "https://docs.kraken.com/api/docs/guides/spot-ratelimits".to_string(),
            },
            VenueCode::FuturesRateLimit => Self::RateLimit {
                message: "Futures API rate limit exceeded.".to_string(),
                suggestion: "Futures uses cost-based budgets: /derivatives endpoints have a \
                             budget of 500 per 10 seconds (sendorder costs 10, editorder costs \
                             10, cancelorder costs 10, batchorder costs 9 + batch size, \
                             cancelallorders costs 25, accounts costs 2). /history endpoints have \
                             a separate pool of 100 tokens replenishing at 100 per 10 minutes. \
                             Reduce request frequency or use batch orders to lower per-order cost."
                    .to_string(),
                retryable: true,
                docs_url: "https://docs.kraken.com/api/docs/guides/futures-rate-limits/"
                    .to_string(),
            },
            VenueCode::AuthRejected => Self::Auth(msg.to_string()),
            VenueCode::UnknownOrder => Self::UnknownOrder(msg.to_string()),
            // A catch-all on purpose: `VenueCode::rejection` classifies every
            // code, so a new coded rejection changes kraken-core only.
            code => match code.rejection() {
                Some(rejection) => Self::coded(msg.to_string(), rejection),
                None => Self::Api(msg.to_string()),
            },
        }
    }

    /// Per-order detail for the human path, printed under the summary line.
    ///
    /// The JSON envelope carries these as typed arrays, but the summary line
    /// has room for neither the transaction ID nor the venue's reason — the
    /// only two facts a caller needs to retry. Empty for every other error.
    pub(crate) fn detail_lines(&self) -> Vec<String> {
        match self {
            Self::PartialCancel {
                totals,
                cancelled,
                already_gone,
                failed,
            } => {
                // Failures first: they are the set the caller has to act on.
                let mut lines: Vec<String> = failed
                    .iter()
                    .map(|f| format!("  failed:       {} — {}", f.txid, f.error))
                    .collect();
                if let Some(totals) = totals {
                    lines.push(format!("  venue count:  {}", totals.count));
                    if let Some(pending) = totals.pending {
                        lines.push(format!("  pending:      {pending}"));
                    }
                }
                lines.extend(
                    already_gone.iter().map(|txid| {
                        format!("  already gone: {txid} — the venue holds no such order")
                    }),
                );
                lines.extend(
                    cancelled
                        .iter()
                        .map(|txid| format!("  cancelled:    {txid}")),
                );
                lines
            }
            Self::Refused(refusal) => refusal_lines(refusal),
            Self::RetryableRead(_) => vec![READ_BACKOFF.to_owned()],
            Self::Coded { rejection, .. } => coded_lines(rejection),
            Self::Unconfirmed(cause) => cause.detail_lines(),
            _ => Vec::new(),
        }
    }

    /// Temporary read failures carry backoff guidance. An uncertain write
    /// requires verification even when its cause would normally allow a retry.
    pub fn to_json_envelope(&self) -> serde_json::Value {
        let mut envelope = self.envelope_fields();
        if self.is_verify_first() {
            envelope["verify_first"] = true.into();
            // A rate-limit lead copies `retryable: true`, but a blind resend could
            // place the unconfirmed order twice.
            if envelope.get("retryable").is_some() {
                envelope["retryable"] = false.into();
            }
            if let Some(suggestion) = envelope.get_mut("suggestion") {
                *suggestion = "Check the state of the original request before any retry.".into();
            }
        }
        envelope
    }

    /// `error` and `message`, with the tag and fields of `fields` flat beside
    /// them; a field named `error` or `message` would overwrite its namesake.
    fn with_flat_fields(&self, fields: &impl Serialize) -> serde_json::Value {
        let mut envelope = serde_json::Map::new();
        envelope.insert("error".into(), self.category().to_string().into());
        envelope.insert("message".into(), self.to_string().into());
        envelope.extend(flat_fields(fields));
        serde_json::Value::Object(envelope)
    }

    fn envelope_fields(&self) -> serde_json::Value {
        match self {
            Self::RetryableRead(message) => serde_json::json!({
                "error": self.category().to_string(),
                "message": message,
                "retryable": true,
                "suggestion": READ_BACKOFF,
            }),
            Self::RateLimit {
                message,
                suggestion,
                retryable,
                docs_url,
            } => serde_json::json!({
                "error": self.category().to_string(),
                "message": message,
                "suggestion": suggestion,
                "retryable": retryable,
                "docs_url": docs_url,
            }),
            // The failure behind each shapes the envelope; their own text leads it.
            Self::Unconfirmed(cause)
            | Self::PartialBatch {
                lead: Some(cause), ..
            } => {
                let mut envelope = cause.envelope_fields();
                envelope["message"] = self.to_string().into();
                envelope
            }
            Self::NotPromotable { message, checklist } => {
                let mut envelope = serde_json::json!({
                    "error": self.category().to_string(),
                    "message": message,
                });
                match serde_json::to_value(checklist.as_ref()) {
                    Ok(checklist) => envelope["checklist"] = checklist,
                    // The category and message still route the refusal.
                    Err(err) => {
                        tracing::warn!(error = %err, "promotion checklist left out of the envelope");
                    }
                }
                envelope
            }
            Self::Refused(refusal) => self.with_flat_fields(refusal.as_ref()),
            Self::Coded { rejection, .. } => self.with_flat_fields(rejection),
            Self::PartialCancel {
                totals,
                cancelled,
                already_gone,
                failed,
            } => {
                let mut result = serde_json::json!({
                    "error": self.category().to_string(),
                    "message": self.to_string(),
                    "cancelled": cancelled,
                    "already_gone_at_venue": already_gone,
                    "failed": failed,
                });
                if let Some(totals) = totals {
                    result["count"] = totals.count.into();
                    if let Some(pending) = totals.pending {
                        result["pending"] = pending.into();
                    }
                }
                result
            }
            _ => serde_json::json!({
                "error": self.category().to_string(),
                "message": self.to_string(),
            }),
        }
    }
}

/// Render `err` with its full source chain (`failure: cause: root`). The
/// protocol error's `Display` names only the failure phase — what killed a
/// `ReplyLost` session lives on `source()` — and the envelope has one
/// `message` field to carry both.
fn with_source_chain(err: &(dyn std::error::Error + 'static)) -> String {
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

/// Arguments that parsed but do not form a valid request. Always `validation`:
/// the user typed a combination the venue's contract forbids, which is the same
/// class of refusal clap itself produces.
impl From<kraken_contract::error::InvalidRequest> for KrakenError {
    fn from(err: kraken_contract::error::InvalidRequest) -> Self {
        Self::Validation(err.to_string())
    }
}

impl From<SpotRejection> for KrakenError {
    fn from(rejection: SpotRejection) -> Self {
        match rejection {
            SpotRejection::Reported(message) => Self::from_kraken_error(&message),
            SpotRejection::RetryableRead(message) => Self::RetryableRead(message),
            SpotRejection::Unconfirmed(message) => {
                // A code-specific remedy assumes the write was refused.
                let cause = match Self::from_kraken_error(&message) {
                    lead @ (Self::RateLimit { .. } | Self::Auth(_)) => lead,
                    _ => Self::Api(message),
                };
                Self::Unconfirmed(Box::new(cause))
            }
        }
    }
}

/// A trade request refused before it is sent: `validation`, as nothing reached
/// the venue, or the category of its code.
impl From<kraken_types::trade::TradeError> for KrakenError {
    fn from(err: kraken_types::trade::TradeError) -> Self {
        match err.rejection() {
            Some(rejection) => Self::coded(err.to_string(), rejection),
            None => Self::Validation(err.to_string()),
        }
    }
}

/// Kraken quoted no rate for a pair it was asked about: the pair is not one
/// it trades, which `validation` tells the caller to fix.
impl From<kraken_fees::FeesError> for KrakenError {
    fn from(err: kraken_fees::FeesError) -> Self {
        Self::Validation(format!(
            "{err}. Check the pair with `kraken pairs --pair <PAIR>`."
        ))
    }
}

/// A trailing-stop deviation live Kraken would refuse, caught before sending.
impl From<kraken_types::futures::DeviationError> for KrakenError {
    fn from(err: kraken_types::futures::DeviationError) -> Self {
        Self::Validation(err.to_string())
    }
}

/// A pair the CLI cannot read: `validation`, as nothing reached the venue.
impl From<kraken_types::SymbolError> for KrakenError {
    fn from(err: kraken_types::SymbolError) -> Self {
        Self::Validation(err.to_string())
    }
}

impl From<kraken_core::Error> for KrakenError {
    fn from(err: kraken_core::Error) -> Self {
        use kraken_core::Error;
        match err {
            // A server rejection is classified exactly like a REST error so callers
            // route on the same stable categories (rate_limit, auth, api, ...).
            Error::ServerRejected(rejection) | Error::FrameRejected(rejection) => rejection.into(),
            Error::NoTokenSource(_) => KrakenError::Auth(err.to_string()),
            // The token arms invert `into_mint_error`.
            Error::TokenRejected(message) => KrakenError::Auth(message),
            // The mint failure carries this binary's own error whole; recover it so
            // nothing — category or rate-limit guidance — is lost crossing the WS layer.
            Error::MintFailed(source) | Error::MintThrottled(source) => {
                match source.downcast::<KrakenError>() {
                    Ok(err) => *err,
                    Err(source) => KrakenError::Api(format!("token mint failed: {source}")),
                }
            }
            Error::MintTimeout(_) => KrakenError::Timeout(err.to_string()),
            Error::Validation(message) => KrakenError::Validation(message),
            Error::Json(e) => KrakenError::Parse(e.to_string()),
            // Everything left is a connection/transport-level fault. The sent-but-
            // unconfirmed phase crosses as the typed `verify_first` flag (surfaced in
            // the envelope); the Display prose restates it for humans.
            Error::ConnectionClosed(_)
            | Error::DialTimeout
            | Error::Unacknowledged
            | Error::ReplyLost(_)
            | Error::Transport(_)
            | Error::ConnectTimeout(_)
            | Error::SendTimeout(_)
            | Error::CloseTimeout(_) => KrakenError::WebSocket {
                verify_first: err.is_verify_first(),
                message: with_source_chain(&err),
            },
        }
    }
}

impl KrakenError {
    /// A failed token mint in the WS layer's terms. The token arms of
    /// `From<kraken_core::Error>` invert it, so the failure reaches the
    /// envelope exactly as the REST call that minted the token would.
    pub(crate) fn into_mint_error(self) -> kraken_core::Error {
        use kraken_core::Error;
        match self {
            // The raw reason: `TokenRejected` returns as `Auth`, which re-adds the prefix.
            Self::Auth(reason) => Error::TokenRejected(reason),
            // Its own variant, so a reconnect give-up ranks it above other mint failures.
            throttle @ Self::RateLimit { .. } => Error::MintThrottled(Box::new(throttle)),
            other => Error::MintFailed(Box::new(other)),
        }
    }
}

impl From<reqwest::Error> for KrakenError {
    fn from(err: reqwest::Error) -> Self {
        // reqwest's Display stops at "error sending request"; the cause
        // (timed out, connection refused) is only on the source chain.
        Self::Network(with_source_chain(&err))
    }
}

const SPOT_REST_RATE_LIMITS_DOCS: &str =
    "https://docs.kraken.com/api/docs/guides/spot-rest-ratelimits/";

/// Why a command refuses the active sign-in key, on REST and on the
/// WebSocket token mint alike.
pub(crate) const SIGN_IN_KEY_EXPIRED: &str = "The sign-in key expired. Run `kraken auth login`, \
                                              or `kraken auth switch api-key` to use the key from \
                                              `kraken auth set`.";

/// kraken-auth is a leaf with no kraken-* dependency, so its categories are
/// decided here, beside the sign-in throttle's guidance.
impl From<kraken_auth::Error> for KrakenError {
    fn from(err: kraken_auth::Error) -> Self {
        use kraken_auth::Error;
        let message = err.to_string();
        match err {
            // The user acts on the cause; `save_login_key` already tried to
            // delete the key.
            Error::Unconfirmed { cause, .. } => Self::from(*cause),
            // The category that every other Kraken call gives the same code.
            Error::KrakenApi { codes, .. } => Self::from_kraken_error(&codes.join(", ")),
            Error::Rejected { status: 429, .. } => Self::RateLimit {
                message,
                suggestion: "Wait a minute, then sign in again.".to_string(),
                retryable: true,
                docs_url: SPOT_REST_RATE_LIMITS_DOCS.to_string(),
            },
            Error::TimedOut(_) => Self::Timeout(message),
            Error::UnexpectedKey { .. } => Self::Api(message),
            Error::Denied
            | Error::AuthorizationFailed(_)
            | Error::ScopeNotGranted { .. }
            | Error::ScopeNotRequested { .. }
            | Error::Rejected {
                status: 400 | 401 | 403,
                ..
            }
            | Error::EmptySecretStdin
            | Error::EmptySecretFile(_) => Self::Auth(message),
            Error::Rejected { .. } => Self::Api(message),
            Error::NoFreePort { .. } | Error::Io(_) => Self::Io(std::io::Error::other(message)),
            Error::InsecureEndpoint(_)
            | Error::ProductionCodeOffKraken(_)
            | Error::Invalid { .. }
            | Error::LifetimeOutOfRange
            | Error::KeyNotStored(_) => Self::Validation(message),
            Error::Http(source) => source.into(),
            Error::Decode(_) | Error::Incomplete(_) => Self::Parse(message),
            Error::Random(_) | Error::ConfigSyntax(_) | Error::ConfigWrite(_) => {
                Self::Config(message)
            }
        }
    }
}

impl From<serde_json::Error> for KrakenError {
    fn from(err: serde_json::Error) -> Self {
        Self::Parse(err.to_string())
    }
}

impl From<tokio::task::JoinError> for KrakenError {
    fn from(err: tokio::task::JoinError) -> Self {
        Self::Task(err.to_string())
    }
}

impl From<url::ParseError> for KrakenError {
    fn from(err: url::ParseError) -> Self {
        Self::Validation(format!("Invalid URL: {err}"))
    }
}

impl From<kraken_recording::Error> for KrakenError {
    fn from(err: kraken_recording::Error) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

/// The engine's texts, recovery hints included, are its own.
impl From<kraken_paper::spot::SpotError> for KrakenError {
    fn from(err: kraken_paper::spot::SpotError) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

impl From<kraken_paper::futures::FuturesError> for KrakenError {
    fn from(err: kraken_paper::futures::FuturesError) -> Self {
        Self::categorized(err.category(), futures_paper_message(&err))
    }
}

/// The engine names what is missing; the CLI names how to recover, or which
/// flag gives it.
fn futures_paper_message(err: &kraken_paper::futures::FuturesError) -> String {
    use kraken_paper::futures::{FuturesError as E, trade::PriceField};
    match err {
        E::NotInitialized => {
            format!("{err}. Run 'kraken futures paper init --fee-rate <rate>' first.")
        }
        E::AlreadyInitialized => format!("{err}. Use 'kraken futures paper reset' to start over."),
        E::Unreadable(_) => {
            format!("{err}. Run 'kraken futures paper reset --fee-rate <rate>' to start over.")
        }
        E::UnknownFormat { .. } => {
            format!(
                "{err}. Upgrade kraken-cli, or run 'kraken futures paper reset --fee-rate <rate>' \
                 to start over."
            )
        }
        E::LeverageUnset { symbol } => format!(
            "No leverage for {symbol}. Pass --leverage, or set a default with 'kraken futures \
             paper set-leverage {symbol} <leverage>'."
        ),
        E::PriceRequired { order_type } => format!("{order_type} orders require --price"),
        E::StopPriceRequired { order_type } => format!("{order_type} orders require --stop-price"),
        E::PriceNotAccepted { field, order_type } => match field {
            PriceField::Price => format!("--price is not valid for {order_type} orders"),
            PriceField::StopPrice => format!(
                "--stop-price is not valid for {order_type} orders: they trail the \
                 --trigger-signal price"
            ),
        },
        E::DeviationRequired => {
            "trailing-stop orders require --trailing-stop-max-deviation".to_owned()
        }
        E::Money(_)
        | E::FeeRate(_)
        | E::Leverage(_)
        | E::Symbol(_)
        | E::NotListed(_)
        | E::NoMarketPrice
        | E::UnpricedQuote(_)
        | E::UnpricedTrigger { .. }
        | E::Deviation(_)
        | E::DeviationPastZero { .. }
        | E::PostOnlyWouldCross
        | E::NothingToReduce
        | E::ReduceExceedsPosition { .. }
        | E::InsufficientMargin { .. }
        | E::OrderNotFound(_)
        | E::ClientOrderNotFound(_)
        | E::Store(_)
        | E::Io(_) => err.to_string(),
    }
}

/// Either paper facade's failure: the engine's refusal keeps its own bridge,
/// and the venue port already speaks this binary's errors.
impl<P> From<kraken_paper::Error<P, KrakenError>> for KrakenError
where
    KrakenError: From<P>,
{
    fn from(err: kraken_paper::Error<P, KrakenError>) -> Self {
        match err {
            kraken_paper::Error::Paper(e) => e.into(),
            kraken_paper::Error::Venue(e) => e,
        }
    }
}

impl From<kraken_paper::spot::UnknownOrderType> for KrakenError {
    fn from(err: kraken_paper::spot::UnknownOrderType) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

impl From<kraken_paper::MoneyError> for KrakenError {
    fn from(err: kraken_paper::MoneyError) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

impl From<kraken_lab::LabError> for KrakenError {
    fn from(err: kraken_lab::LabError) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

impl From<kraken_recipe::RecipeError> for KrakenError {
    fn from(err: kraken_recipe::RecipeError) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

impl From<kraken_workspace::WorkspaceError> for KrakenError {
    fn from(err: kraken_workspace::WorkspaceError) -> Self {
        let message = err.to_string();
        match err {
            kraken_workspace::WorkspaceError::NotPromotable { checklist, .. } => {
                Self::NotPromotable { message, checklist }
            }
            other => Self::categorized(other.category(), message),
        }
    }
}

/// A live-workspace gate refusal: the domain's prose, plus the same facts as
/// typed envelope fields.
impl From<Refusal> for KrakenError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Money(err) => err.into(),
            refusal @ (Refusal::OverAllocated { .. }
            | Refusal::Unverified { .. }
            | Refusal::Budget { .. }) => Self::Refused(Box::new(refusal)),
        }
    }
}

impl From<kraken_replay::ReplayError> for KrakenError {
    fn from(err: kraken_replay::ReplayError) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

impl From<kraken_session::SessionError> for KrakenError {
    fn from(err: kraken_session::SessionError) -> Self {
        Self::categorized(err.category(), err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, KrakenError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_throttled_sign_in_is_a_retryable_rate_limit() {
        let throttled = kraken_auth::Error::Rejected {
            status: 429,
            code: "unexpected response".into(),
        };
        assert!(matches!(
            KrakenError::from(throttled),
            KrakenError::RateLimit {
                retryable: true,
                ..
            }
        ));
    }

    #[test]
    fn a_rate_limited_key_request_stays_a_retryable_rate_limit() {
        let rejected = kraken_auth::Error::KrakenApi {
            status: 200,
            codes: vec!["EAPI:Rate limit exceeded".into()],
        };
        assert!(matches!(
            KrakenError::from(rejected),
            KrakenError::RateLimit {
                retryable: true,
                ..
            }
        ));
    }

    /// A funds refusal on workspace `prod`: 4 USD asked, 3.4844 free.
    fn budget_refusal(reconciled: bool) -> KrakenError {
        use rust_decimal_macros::dec;
        KrakenError::from(Refusal::Budget {
            workspace: "prod".parse().unwrap(),
            funding: "USD".into(),
            available: dec!(3.4844),
            required: dec!(4),
            reconciled,
            exit: false,
        })
    }

    fn backing(account: Option<rust_decimal::Decimal>) -> Box<kraken_workspace::backing::Backing> {
        Box::new(kraken_workspace::backing::Backing::evaluate(
            "USD",
            rust_decimal::Decimal::ONE_HUNDRED,
            kraken_workspace::backing::Claims::known(rust_decimal::Decimal::ZERO),
            account,
        ))
    }

    /// A gate refusal's envelope carries its facts as typed fields beside the
    /// prose — the agent-facing half of the output contract. Field names and
    /// the `refusal` tag values are pinned: agents route on them.
    #[test]
    fn a_refusal_envelope_carries_typed_fields_beside_the_message() {
        let envelope = budget_refusal(true).to_json_envelope();
        assert_eq!(envelope["error"], "validation");
        assert_eq!(envelope["refusal"], "allocation_budget");
        assert_eq!(envelope["workspace"], "prod");
        assert_eq!(envelope["funding"], "USD");
        assert_eq!(envelope["available"], "3.4844");
        assert_eq!(envelope["required"], "4");
        assert_eq!(envelope["reconciled"], true);
        assert!(envelope.get("exit").is_none(), "{envelope}");
        assert!(
            envelope["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("Validation error: Insufficient USD")),
            "the prose stays byte-compatible with the plain form it replaced"
        );
    }

    /// The backing refusals carry the whole backing object, so an agent reads
    /// the same shape a successful command stamps.
    #[test]
    fn a_backing_refusal_envelope_carries_the_backing_object() {
        let err = KrakenError::from(Refusal::Unverified {
            workspace: "prod".parse().unwrap(),
            backing: backing(None),
        });
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["refusal"], "unverified");
        assert_eq!(envelope["backing"]["status"], "unverified");
        assert_eq!(envelope["backing"]["allocation"], "100");
        assert!(envelope["backing"]["account"].is_null());
    }

    /// The table render shows the same facts as rows under the error line —
    /// the human-facing half of the same contract.
    #[test]
    fn a_refusal_renders_its_facts_as_detail_rows() {
        let lines = budget_refusal(false).detail_lines().join("\n");
        assert!(lines.contains("allocation budget"), "{lines}");
        assert!(lines.contains("workspace:  prod"), "{lines}");
        assert!(lines.contains("available:  3.4844 USD"), "{lines}");
        assert!(lines.contains("required:   4 USD"), "{lines}");
        assert!(lines.contains("may be stale"), "{lines}");
    }

    /// Each backing refusal must name itself, not the other — an unverified
    /// outage mislabelled "over-allocated" sends the user moving funds instead
    /// of fixing credentials.
    #[test]
    fn each_backing_refusal_names_its_own_kind() {
        let unverified = KrakenError::from(Refusal::Unverified {
            workspace: "prod".parse().unwrap(),
            backing: backing(None),
        });
        assert!(
            unverified
                .detail_lines()
                .join("\n")
                .contains("backing unverified"),
            "{:?}",
            unverified.detail_lines()
        );
        let over = KrakenError::from(Refusal::OverAllocated {
            workspace: "prod".parse().unwrap(),
            backing: backing(Some(rust_decimal::Decimal::new(50, 0))),
        });
        assert!(
            over.detail_lines()
                .join("\n")
                .contains("backing over-allocated"),
            "{:?}",
            over.detail_lines()
        );
    }

    /// The `error` code is published, so each case names its category as a
    /// literal: in its own crate and again after the bridge.
    fn assert_categories_pinned<E>(
        cases: impl IntoIterator<Item = (E, ErrorCategory)>,
        category: impl Fn(&E) -> ErrorCategory,
    ) where
        E: std::fmt::Display,
        KrakenError: From<E>,
    {
        for (err, expected) in cases {
            let text = err.to_string();
            assert_eq!(category(&err), expected, "crate category: {text}");
            assert_eq!(
                KrakenError::from(err).category(),
                expected,
                "bridged: {text}"
            );
        }
    }

    /// One store failure per recording failure mode; `Engine` exists only
    /// with the DuckDB feature.
    fn recording_failures() -> [(kraken_recording::Error, ErrorCategory); 3] {
        [
            (
                kraken_recording::Error::Rejected("in use".into()),
                ErrorCategory::Validation,
            ),
            (
                kraken_recording::Error::Damaged("bad line".into()),
                ErrorCategory::Parse,
            ),
            (
                kraken_recording::Error::Io(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
        ]
    }

    fn not_json() -> serde_json::Error {
        serde_json::from_str::<u8>("{").expect_err("not a number")
    }

    #[test]
    fn every_recording_failure_lands_on_its_pinned_category() {
        assert_categories_pinned(recording_failures(), kraken_recording::Error::category);
    }

    #[test]
    fn every_spot_paper_failure_lands_on_its_pinned_category() {
        use kraken_paper::spot::SpotError;
        let money = kraken_paper::validate_money(rust_decimal::Decimal::ZERO, "Volume")
            .expect_err("zero is not money");
        let refusals = [
            (SpotError::Money(money), ErrorCategory::Validation),
            (
                SpotError::Symbol(kraken_types::SymbolError::UnknownPair("NOPEUSD".into())),
                ErrorCategory::Validation,
            ),
            (
                SpotError::CashShort {
                    currency: "USD".into(),
                    available: rust_decimal::Decimal::new(5, 0),
                    required: rust_decimal::Decimal::new(1005, 2),
                },
                ErrorCategory::Validation,
            ),
            (
                SpotError::BalanceShort {
                    asset: "BTC".into(),
                    available: rust_decimal::Decimal::new(5, 3),
                    required: rust_decimal::Decimal::new(5, 0),
                },
                ErrorCategory::Validation,
            ),
            (
                SpotError::OrderNotFound {
                    id: "PAPER-99999".into(),
                },
                ErrorCategory::Validation,
            ),
            (SpotError::NotInitialized, ErrorCategory::Validation),
            (SpotError::MissingSimulationFees, ErrorCategory::Validation),
            (SpotError::AlreadyInitialized, ErrorCategory::Validation),
            (
                SpotError::NewerJournal {
                    found: 2,
                    supported: 1,
                },
                ErrorCategory::Config,
            ),
        ];
        let journal = recording_failures().map(|(err, cat)| (SpotError::Journal(err), cat));
        assert_categories_pinned(refusals.into_iter().chain(journal), SpotError::category);
    }

    #[test]
    fn every_paper_input_refusal_lands_on_its_pinned_category() {
        use kraken_paper::{MoneyError, spot::UnknownOrderType};
        assert_categories_pinned(
            [
                (
                    MoneyError::NotPositive {
                        what: "Volume".into(),
                    },
                    ErrorCategory::Validation,
                ),
                (
                    MoneyError::AboveCap {
                        what: "Volume".into(),
                    },
                    ErrorCategory::Validation,
                ),
            ],
            MoneyError::category,
        );
        assert_categories_pinned(
            [(UnknownOrderType("stop".into()), ErrorCategory::Validation)],
            UnknownOrderType::category,
        );
    }

    /// A venue failure inside a paper verb reaches the envelope untouched.
    #[test]
    fn a_paper_venue_failure_keeps_the_venues_error() {
        let err: KrakenError =
            kraken_paper::Error::<kraken_paper::spot::SpotError, KrakenError>::Venue(
                KrakenError::Parse("Empty ticker response for X".into()),
            )
            .into();
        assert_eq!(err.category(), ErrorCategory::Parse);
        assert_eq!(err.to_string(), "Parse error: Empty ticker response for X");
    }

    #[test]
    fn every_futures_paper_failure_lands_on_its_pinned_category() {
        use kraken_paper::futures::{
            FuturesError,
            trade::{OrderType, PriceField, TriggerSignal},
            types::Perpetual,
        };
        let perpetual = || "PF_ETHUSD".parse::<Perpetual>().unwrap();
        let money = kraken_paper::validate_money(rust_decimal::Decimal::ZERO, "Size")
            .expect_err("zero is not money");
        let validation = [
            FuturesError::Money(money),
            FuturesError::FeeRate(kraken_paper::RateOutOfRange(rust_decimal::Decimal::TWO)),
            FuturesError::Leverage(kraken_paper::futures::types::LeverageOutOfRange(
                rust_decimal::Decimal::ZERO,
            )),
            FuturesError::Symbol("XBTUSD".parse::<Perpetual>().unwrap_err()),
            FuturesError::NotListed(perpetual()),
            FuturesError::LeverageUnset {
                symbol: perpetual(),
            },
            FuturesError::PriceRequired {
                order_type: OrderType::Limit,
            },
            FuturesError::StopPriceRequired {
                order_type: OrderType::Stop,
            },
            FuturesError::PriceNotAccepted {
                field: PriceField::StopPrice,
                order_type: OrderType::TrailingStop,
            },
            FuturesError::DeviationRequired,
            FuturesError::Deviation(kraken_types::futures::DeviationError::PercentOutOfRange(
                rust_decimal::Decimal::ONE_HUNDRED,
            )),
            FuturesError::DeviationPastZero {
                max_deviation: rust_decimal::Decimal::ONE_HUNDRED,
                unit: kraken_paper::futures::trade::DeviationUnit::Percent,
                anchor: rust_decimal::Decimal::ONE,
            },
            FuturesError::NoMarketPrice,
            FuturesError::PostOnlyWouldCross,
            FuturesError::NothingToReduce,
            FuturesError::ReduceExceedsPosition {
                requested: rust_decimal::Decimal::TWO,
                position: rust_decimal::Decimal::ONE,
            },
            FuturesError::InsufficientMargin {
                required: rust_decimal::Decimal::TWO,
                available: rust_decimal::Decimal::ONE,
            },
            FuturesError::OrderNotFound("o1".into()),
            FuturesError::ClientOrderNotFound("c1".into()),
            FuturesError::NotInitialized,
            FuturesError::AlreadyInitialized,
        ]
        .map(|err| (err, ErrorCategory::Validation));
        let others = [
            (
                FuturesError::UnpricedQuote(perpetual()),
                ErrorCategory::Parse,
            ),
            (
                FuturesError::UnpricedTrigger {
                    symbol: perpetual(),
                    signal: TriggerSignal::Index,
                },
                ErrorCategory::Parse,
            ),
            (FuturesError::Unreadable(not_json()), ErrorCategory::Parse),
            (
                FuturesError::UnknownFormat { found: 3 },
                ErrorCategory::Config,
            ),
            (
                FuturesError::Io(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
        ];
        let store = recording_failures().map(|(err, cat)| (FuturesError::Store(err), cat));
        assert_categories_pinned(
            validation.into_iter().chain(others).chain(store),
            FuturesError::category,
        );
    }

    /// The futures hints are the CLI's own text: how to recover, and which flag
    /// gives what the engine found missing.
    #[test]
    fn a_futures_paper_refusal_names_the_cli_recovery() {
        use kraken_paper::futures::FuturesError;
        let not_initialized = KrakenError::from(FuturesError::NotInitialized).to_string();
        assert!(
            not_initialized.ends_with("Run 'kraken futures paper init --fee-rate <rate>' first."),
            "{not_initialized}"
        );
        let unset = KrakenError::from(FuturesError::LeverageUnset {
            symbol: "PF_ETHUSD".parse().unwrap(),
        })
        .to_string();
        assert!(
            unset.contains("'kraken futures paper set-leverage PF_ETHUSD <leverage>'"),
            "the refusal says what to run: {unset}"
        );
    }

    #[test]
    fn every_session_failure_lands_on_its_pinned_category() {
        use kraken_session::SessionError;
        let failures = [
            (
                SessionError::Rejected("session x not found".into()),
                ErrorCategory::Validation,
            ),
            (
                SessionError::IncompatibleManifest {
                    found: "2.0".into(),
                    expected: "1.0".into(),
                },
                ErrorCategory::Config,
            ),
            (
                SessionError::Damaged("expected value at line 1".into()),
                ErrorCategory::Parse,
            ),
            (
                SessionError::Io(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
        ];
        let recording = recording_failures().map(|(err, cat)| (SessionError::Recording(err), cat));
        assert_categories_pinned(
            failures.into_iter().chain(recording),
            SessionError::category,
        );
    }

    #[test]
    fn every_replay_failure_lands_on_its_pinned_category() {
        use kraken_replay::ReplayError;
        let failures = [
            (
                ReplayError::NotStopped {
                    session: "s1".into(),
                },
                ErrorCategory::Validation,
            ),
            (
                ReplayError::NewerJournal { skipped: 2 },
                ErrorCategory::Config,
            ),
            (
                ReplayError::NoEpoch {
                    session: "s1".into(),
                },
                ErrorCategory::Validation,
            ),
            (
                ReplayError::Source("tape:t has no JSONL file".into()),
                ErrorCategory::Validation,
            ),
            (
                ReplayError::Emit(std::io::Error::other("sink gone")),
                ErrorCategory::Io,
            ),
            (ReplayError::Render(not_json()), ErrorCategory::Parse),
            (
                ReplayError::Paper(kraken_paper::spot::SpotError::NotInitialized),
                ErrorCategory::Validation,
            ),
            (
                ReplayError::NoMark {
                    symbol: kraken_types::Symbol::from_wire("BTC/USD").unwrap(),
                    tape: "tape:t".into(),
                },
                ErrorCategory::Validation,
            ),
            (
                ReplayError::CursorIo(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
            (ReplayError::DamagedCursor(not_json()), ErrorCategory::Parse),
        ];
        let recording = recording_failures().map(|(err, cat)| (ReplayError::Recording(err), cat));
        assert_categories_pinned(failures.into_iter().chain(recording), ReplayError::category);
    }

    #[test]
    fn every_lab_failure_lands_on_its_pinned_category() {
        use kraken_lab::LabError;
        let failures = [
            (
                LabError::NoEpoch {
                    session: "s1".into(),
                },
                ErrorCategory::Validation,
            ),
            (
                LabError::ExperimentNotFound("m1".into()),
                ErrorCategory::Validation,
            ),
            (
                LabError::ExperimentExists("m1".into()),
                ErrorCategory::Validation,
            ),
            (
                LabError::Spec("an experiment needs a hypothesis".into()),
                ErrorCategory::Validation,
            ),
            (
                LabError::Damaged("experiment file tampered".into()),
                ErrorCategory::Parse,
            ),
            (
                LabError::Store(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
            (
                LabError::Session(kraken_session::SessionError::Damaged("bad line".into())),
                ErrorCategory::Parse,
            ),
            (
                LabError::Replay(kraken_replay::ReplayError::NotStopped {
                    session: "s1".into(),
                }),
                ErrorCategory::Validation,
            ),
        ];
        let recording = recording_failures().map(|(err, cat)| (LabError::Recording(err), cat));
        assert_categories_pinned(failures.into_iter().chain(recording), LabError::category);
    }

    #[test]
    fn every_recipe_failure_lands_on_its_pinned_category() {
        use kraken_recipe::RecipeError;
        let failures = [
            (
                RecipeError::NotFound("btc-levels".into()),
                ErrorCategory::Validation,
            ),
            (
                RecipeError::Exists("btc-levels".into()),
                ErrorCategory::Validation,
            ),
            (
                RecipeError::Spec("session 's1' has no strategy label".into()),
                ErrorCategory::Validation,
            ),
            (
                RecipeError::Incompatible {
                    found: "2.0".into(),
                    expected: "1.0".into(),
                },
                ErrorCategory::Config,
            ),
            (
                RecipeError::Damaged("recipe 'x' cannot be decoded".into()),
                ErrorCategory::Parse,
            ),
            (
                RecipeError::Store(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
        ];
        let recording = recording_failures().map(|(err, cat)| (RecipeError::Recording(err), cat));
        assert_categories_pinned(failures.into_iter().chain(recording), RecipeError::category);
    }

    fn checklist() -> Box<kraken_workspace::promote::PromotionChecklist> {
        Box::new(kraken_workspace::promote::PromotionChecklist {
            workspace: "w1".into(),
            mode: kraken_workspace::WorkspaceMode::Paper,
            promotable: false,
            criteria: Vec::new(),
            experiments: Vec::new(),
            manual_trades_in_windows: 0,
            blockers: vec!["no sealed experiment".into()],
        })
    }

    #[test]
    fn every_workspace_failure_lands_on_its_pinned_category() {
        use kraken_workspace::{WorkspaceError, WorkspaceMode};
        let validation = [
            WorkspaceError::NotFound("btc-momentum".into()),
            WorkspaceError::Exists("btc-momentum".into()),
            WorkspaceError::Spec("Invalid workspace name".into()),
            WorkspaceError::MissingPaperFees,
            WorkspaceError::CapitalManaged("capital is fixed at create".into()),
            WorkspaceError::PairNotAllowed {
                pair: "SOL/USD".into(),
                workspace: "scalper".into(),
                allowed: "BTC/USD".into(),
            },
            WorkspaceError::RelativePrice {
                price: "+10".into(),
                mode: WorkspaceMode::Live,
            },
            WorkspaceError::NoPaperEquivalent {
                what: "withdraw".into(),
                workspace: "w1".into(),
            },
            WorkspaceError::NotInLiveWorkspace {
                what: "withdraw".into(),
                workspace: "w1".into(),
            },
            WorkspaceError::FuturesUnscoped {
                workspace: "w1".into(),
            },
            WorkspaceError::SimulationOnLiveLedger {
                what: "paper buy".into(),
                workspace: "w1".into(),
                live_verb: "order buy".into(),
            },
            WorkspaceError::NotReproducibleOnLiveLedger {
                what: "replay".into(),
                workspace: "w1".into(),
            },
            WorkspaceError::ReplayOnAccount,
            WorkspaceError::ReplayNotClosable,
            WorkspaceError::ReplayNotReadable,
            WorkspaceError::SessionActive {
                session: "s1".into(),
            },
            WorkspaceError::NoActiveSession,
            WorkspaceError::SessionNotFound {
                reference: "s9".into(),
                known: "s1".into(),
            },
            WorkspaceError::LabelTaken {
                label: "run".into(),
                session: "s1".into(),
            },
            WorkspaceError::NotPromotable {
                workspace: "w1".into(),
                checklist: checklist(),
            },
            WorkspaceError::AllocationUncovered {
                currency: "USD".into(),
                backing: backing(Some(rust_decimal::Decimal::TEN)),
            },
            WorkspaceError::AllocationUnchecked {
                currency: "USD".into(),
                backing: backing(None),
            },
            WorkspaceError::Paper(kraken_paper::spot::SpotError::NotInitialized),
            WorkspaceError::Pair(kraken_types::SymbolError::UnknownPair("NOPEUSD".into())),
        ]
        .map(|err| (err, ErrorCategory::Validation));
        let others = [
            (
                WorkspaceError::Session(kraken_session::SessionError::Damaged("bad".into())),
                ErrorCategory::Parse,
            ),
            (
                WorkspaceError::Incompatible {
                    found: "2.0".into(),
                    expected: "1.0".into(),
                },
                ErrorCategory::Config,
            ),
            (
                WorkspaceError::Damaged {
                    name: "w1".into(),
                    what: "not json".into(),
                },
                ErrorCategory::Parse,
            ),
            (
                WorkspaceError::Store(std::io::Error::other("disk gone")),
                ErrorCategory::Io,
            ),
        ];
        let recording =
            recording_failures().map(|(err, cat)| (WorkspaceError::Recording(err), cat));
        assert_categories_pinned(
            validation.into_iter().chain(others).chain(recording),
            WorkspaceError::category,
        );
    }

    /// Agents and skills retry on these exact envelope messages, CLI hints
    /// included, so each stays byte-stable across the bridge.
    #[test]
    fn a_bridged_failure_keeps_the_exact_text_agents_retry_on() {
        use kraken_paper::spot::{SpotError, UnknownOrderType};
        let money = kraken_paper::validate_money(rust_decimal::Decimal::ZERO, "Volume")
            .expect_err("zero is not money");
        let cases: [(KrakenError, &str); 17] = [
            (
                SpotError::Money(money).into(),
                "Validation error: Volume must be a positive number",
            ),
            (
                SpotError::Symbol(kraken_types::SymbolError::UnknownPair("NOPEUSD".into())).into(),
                "Validation error: Unknown pair 'NOPEUSD'. Use slash format (e.g., BTC/USD) for \
                 uncommon pairs.",
            ),
            (
                SpotError::BalanceShort {
                    asset: "BTC".into(),
                    available: rust_decimal::Decimal::new(5, 3),
                    required: rust_decimal::Decimal::new(5, 0),
                }
                .into(),
                "Validation error: Insufficient BTC balance. Available: 0.00500000, Required: \
                 5.00000000",
            ),
            (
                SpotError::CashShort {
                    currency: "USD".into(),
                    available: rust_decimal::Decimal::new(5, 0),
                    required: rust_decimal::Decimal::new(1005, 2),
                }
                .into(),
                "Validation error: Insufficient USD balance. Available: 5.00, Required: 10.05",
            ),
            (
                SpotError::OrderNotFound {
                    id: "PAPER-99999".into(),
                }
                .into(),
                "Validation error: Order PAPER-99999 not found in open orders",
            ),
            (
                SpotError::Journal(std::io::Error::other("disk gone").into()).into(),
                "I/O error: disk gone",
            ),
            (
                SpotError::Journal(kraken_recording::Error::Rejected("in use".into())).into(),
                "Validation error: in use",
            ),
            (
                SpotError::NotInitialized.into(),
                "Validation error: Paper account not initialized. Create a workspace: 'kraken \
                 paper init <name> --capital <amount> --fee-rate <rate>'.",
            ),
            (
                SpotError::AlreadyInitialized.into(),
                "Validation error: Paper account already initialized. Use 'kraken paper reset' to \
                 start over.",
            ),
            (
                SpotError::NewerJournal {
                    found: 2,
                    supported: 1,
                }
                .into(),
                "Configuration error: account log record version 2 is newer than this build \
                 supports (1); upgrade kraken",
            ),
            (
                UnknownOrderType("stop".into()).into(),
                "Validation error: Invalid order type 'stop'. Must be 'market' or 'limit'.",
            ),
            (
                kraken_lab::LabError::ExperimentNotFound("m1".into()).into(),
                "Validation error: experiment 'm1' not found; run 'kraken lab new m1' first",
            ),
            (
                kraken_recipe::RecipeError::NotFound("btc-levels".into()).into(),
                "Validation error: recipe 'btc-levels' not found; list local recipes with 'kraken \
                 recipe list'",
            ),
            (
                kraken_workspace::WorkspaceError::NotFound("btc-momentum".into()).into(),
                "Validation error: Workspace 'btc-momentum' not found. Create it with 'kraken \
                 workspace create btc-momentum --capital <amount> --mode paper --fee-rate <rate>'.",
            ),
            (
                kraken_replay::ReplayError::NotStopped {
                    session: "s1".into(),
                }
                .into(),
                "Validation error: session 's1' has no final summary to anchor on; run 'kraken \
                 session stop' first",
            ),
            (
                kraken_replay::ReplayError::NoMark {
                    symbol: kraken_types::Symbol::from_wire("BTC/USD").unwrap(),
                    tape: "tape:t".into(),
                }
                .into(),
                "Validation error: no recorded BTC/USD mark at this tape position yet; wait for \
                 the replay to reach a price frame (source tape:t)",
            ),
            (
                kraken_session::SessionError::IncompatibleManifest {
                    found: "2.0".into(),
                    expected: "1.0".into(),
                }
                .into(),
                "Configuration error: session manifest version 2.0 is incompatible with this \
                 build (expects 1.0)",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }

    /// Only the prefix is pinned: the detail after it is serde's own text.
    #[test]
    fn a_damaged_replay_cursor_reads_as_a_damaged_venue_cursor() {
        let err = KrakenError::from(kraken_replay::ReplayError::DamagedCursor(not_json()));
        assert!(
            err.to_string()
                .starts_with("Parse error: damaged venue cursor: "),
            "{err}"
        );
    }

    /// A paper-mode refusal of a money surface names the promotion path, the
    /// only way to reach it from a paper workspace.
    #[test]
    fn a_paper_workspace_refusal_names_the_promotion_path() {
        let err = KrakenError::from(kraken_workspace::WorkspaceError::NoPaperEquivalent {
            what: "withdraw".into(),
            workspace: "w1".into(),
        });
        assert!(
            err.to_string().contains("workspace promote"),
            "the refusal names the promotion path: {err}"
        );
    }

    /// The checklist rides the refusal's envelope, so an agent reads what is
    /// missing instead of re-parsing prose.
    #[test]
    fn a_refused_promotion_carries_its_checklist() {
        let err = KrakenError::from(kraken_workspace::WorkspaceError::NotPromotable {
            workspace: "w1".into(),
            checklist: checklist(),
        });
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "validation");
        assert_eq!(envelope["checklist"]["blockers"][0], "no sealed experiment");
    }

    /// The app adds only its category's prefix; the text is the domain's own.
    #[test]
    fn a_domain_failure_keeps_its_own_text_behind_the_category_prefix() {
        use kraken_session::SessionError;
        let cases = [
            (
                SessionError::Rejected("session x not found".into()),
                "Validation error: ",
            ),
            (
                SessionError::IncompatibleManifest {
                    found: "2.0".into(),
                    expected: "1.0".into(),
                },
                "Configuration error: ",
            ),
            (SessionError::Damaged("bad line".into()), "Parse error: "),
            (
                SessionError::Io(std::io::Error::other("disk gone")),
                "I/O error: ",
            ),
        ];
        for (err, prefix) in cases {
            let text = err.to_string();
            assert_eq!(
                KrakenError::from(err).to_string(),
                format!("{prefix}{text}")
            );
        }
    }

    /// Context lands after the category's prefix, never before it.
    #[test]
    fn rewording_keeps_the_category_prefix_first() {
        let err = KrakenError::Network("connection reset".into())
            .reword(|message| format!("Futures check: {message}"));
        assert_eq!(
            err.to_string(),
            "Network error: Futures check: connection reset"
        );
    }

    #[test]
    fn rewording_a_rate_limit_keeps_its_guidance() {
        let err = KrakenError::from_kraken_error("EAPI:Rate limit exceeded")
            .reword(|message| format!("context: {message}"));
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["retryable"], true);
        assert_eq!(envelope["docs_url"], SPOT_REST_RATE_LIMITS_DOCS);
        assert!(
            envelope["message"]
                .as_str()
                .unwrap()
                .starts_with("context: ")
        );
    }

    /// A mint failure crosses the WS layer and back unchanged, so the token
    /// mint never re-labels the REST failure behind it.
    #[test]
    fn a_mint_failure_comes_back_as_the_failure_it_was() {
        for failure in [
            KrakenError::Auth("EAPI:Invalid key".into()),
            KrakenError::from_kraken_error("EOrder:Rate limit exceeded"),
            KrakenError::Network("connection reset".into()),
        ] {
            let (category, text) = (failure.category(), failure.to_string());
            let back = KrakenError::from(failure.into_mint_error());
            assert_eq!(back.category(), category, "{text}");
            assert_eq!(back.to_string(), text);
        }
    }

    /// The throttle keeps its own WS variant: a reconnect give-up ranks it.
    #[test]
    fn a_throttled_mint_is_a_mint_throttle() {
        let throttle = KrakenError::from_kraken_error("EAPI:Rate limit exceeded");
        assert!(matches!(
            throttle.into_mint_error(),
            kraken_core::Error::MintThrottled(_)
        ));
    }

    /// `ReplyLost`'s Display names only the failure phase; the envelope's one
    /// `message` must still carry the cause from the source chain.
    #[test]
    fn reply_lost_envelope_message_names_the_underlying_cause() {
        let err = kraken_core::Error::ReplyLost(Box::new(kraken_core::Error::Transport(
            "socket reset".into(),
        )));
        let mapped = KrakenError::from(err);
        assert!(mapped.to_string().contains("socket reset"), "got: {mapped}");
    }

    #[test]
    fn mixed_spot_codes_keep_the_same_recovery_in_either_order() {
        use kraken_core::RequestEffect::{MayWrite, ReadOnly};

        let busy = "EService:Busy";
        let internal = "EGeneral:Internal error";
        let limit = "EAPI:Rate limit exceeded";
        let key = "EAPI:Invalid key";
        let minimum = "EOrder:Order minimum not met";
        for (effect, other, lead, category, retryable) in [
            (ReadOnly, busy, limit, "rate_limit", Some(true)),
            (ReadOnly, limit, key, "auth", None),
            (ReadOnly, "EOrder:Insufficient funds", key, "auth", None),
            (MayWrite, minimum, key, "auth", None),
            (MayWrite, internal, limit, "rate_limit", Some(false)),
            (MayWrite, internal, key, "auth", None),
            (MayWrite, internal, minimum, "api", None),
        ] {
            for codes in [[other, lead], [lead, other]] {
                let rejection =
                    SpotRejection::from_codes(codes.map(str::to_owned).into(), effect).unwrap();
                let envelope = KrakenError::from(rejection).to_json_envelope();
                assert_eq!(envelope["error"], category);
                assert_eq!(envelope["retryable"].as_bool(), retryable);
                assert_eq!(
                    envelope["verify_first"] == true,
                    effect == MayWrite && codes.contains(&internal)
                );
                assert_eq!(envelope["docs_url"].is_string(), category == "rate_limit");
                assert!(envelope.get("code").is_none());
                let message = envelope["message"].as_str().unwrap();
                assert!(codes.iter().all(|code| message.contains(code)));
            }
        }
    }

    #[test]
    fn from_kraken_error_spot_rest_rate_limit() {
        let envelope =
            KrakenError::from_kraken_error("EAPI:Rate limit exceeded").to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["retryable"], true);
        assert_eq!(envelope["docs_url"], SPOT_REST_RATE_LIMITS_DOCS);
    }

    #[test]
    fn from_kraken_error_eservice_throttled_with_space() {
        let err = KrakenError::from_kraken_error("EService: Throttled: 1741500000");
        assert_eq!(err.category(), ErrorCategory::RateLimit);
    }

    #[test]
    fn from_kraken_error_trading_engine() {
        let envelope =
            KrakenError::from_kraken_error("EOrder:Rate limit exceeded").to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["retryable"], true);
        assert_eq!(
            envelope["docs_url"],
            "https://docs.kraken.com/api/docs/guides/spot-ratelimits"
        );
    }

    /// One unconfirmed cancel in a sweep flags the whole envelope; a plain
    /// failure does not.
    #[test]
    fn a_cancel_sweep_surfaces_an_unconfirmed_failure() {
        let sweep = |verify_first| KrakenError::PartialCancel {
            totals: None,
            cancelled: vec!["OA".into()],
            already_gone: Vec::new(),
            failed: vec![CancelFailure {
                txid: "OB".into(),
                error: "timed out".into(),
                verify_first,
            }],
        };

        let unconfirmed = sweep(true).to_json_envelope();
        let plain = sweep(false).to_json_envelope();

        assert_eq!(unconfirmed["verify_first"], true);
        assert_eq!(unconfirmed["failed"][0]["verify_first"], true);
        assert!(plain.get("verify_first").is_none());
        assert!(plain["failed"][0].get("verify_first").is_none());
    }

    #[test]
    fn partial_cancel_preserves_the_venue_count_and_pending_verdict() {
        for pending in [Some(true), None] {
            let error = KrakenError::PartialCancel {
                totals: Some(CancelCount { count: 1, pending }),
                cancelled: Vec::new(),
                already_gone: Vec::new(),
                failed: vec![CancelFailure {
                    txid: "OB".into(),
                    error: "permission denied".into(),
                    verify_first: false,
                }],
            };
            let envelope = error.to_json_envelope();
            assert_eq!(error.is_verify_first(), pending == Some(true));
            assert_eq!(envelope["count"], 1);
            assert_eq!(
                envelope.get("pending").map(|v| v.as_bool().unwrap()),
                pending
            );
            assert_eq!(
                envelope.get("verify_first").map(|v| v.as_bool().unwrap()),
                pending
            );
            assert_eq!(
                envelope["message"],
                "venue reported a cancellation count of 1; 1 request(s) failed"
            );
        }
    }

    #[test]
    fn from_kraken_error_futures_api_limit() {
        let envelope = KrakenError::from_kraken_error("apiLimitExceeded").to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["retryable"], true);
        assert_eq!(
            envelope["docs_url"],
            "https://docs.kraken.com/api/docs/guides/futures-rate-limits/"
        );
    }

    #[test]
    fn from_kraken_error_auth() {
        let err = KrakenError::from_kraken_error("EAPI:Invalid key");
        assert_eq!(err.category(), ErrorCategory::Auth);
    }

    /// Agents that route on `error` and `message` see no change; the code is
    /// added beside them.
    #[test]
    fn an_order_under_the_minimum_keeps_its_envelope_and_gains_a_code() {
        let text = "EGeneral:Invalid arguments:volume minimum not met";
        let envelope = KrakenError::from_kraken_error(text).to_json_envelope();
        assert_eq!(envelope["error"], "api");
        assert_eq!(envelope["message"], text);
        assert_eq!(envelope["code"], "order_below_minimum");
    }

    #[test]
    fn an_uncoded_kraken_error_has_no_code() {
        let envelope =
            KrakenError::from_kraken_error("EOrder:Insufficient funds").to_json_envelope();
        assert_eq!(envelope.get("code"), None);
    }

    #[test]
    fn a_non_ecp_rejection_names_the_retail_market_and_onboarding_step() {
        let raw = "EOrder:Reduce only:Non-ECP";
        let envelope = KrakenError::from_kraken_error(raw).to_json_envelope();
        assert_eq!(envelope["code"], "non_ecp");
        assert_eq!(envelope["error"], "api");
        let message = envelope["message"].as_str().unwrap();
        assert!(message.starts_with(raw));
        assert!(message.contains("Do not retry this order or switch pairs automatically"));
        assert!(message.contains("Unlock"));
        assert!(message.contains(":BTNL"));
        assert!(envelope.get("retryable").is_none());
        assert!(envelope.get("verify_first").is_none());
        let other = KrakenError::from_kraken_error("EOrder:Reduce only").to_json_envelope();
        assert!(other.get("code").is_none());
    }

    /// A user read "Insufficient margin" as their own margin. Kraken
    /// means its margin pool, so the account is not the cause.
    #[test]
    fn the_margin_pool_error_says_the_account_is_not_the_cause() {
        let envelope =
            KrakenError::from_kraken_error("EOrder:Insufficient margin").to_json_envelope();
        assert_eq!(envelope["error"], "api");
        assert_eq!(envelope["code"], "margin_pool_unavailable");
        assert!(
            envelope["message"]
                .as_str()
                .unwrap()
                .contains("not the cause")
        );
        assert_eq!(envelope.get("verify_first"), None);
    }

    #[test]
    fn from_kraken_error_permission() {
        let err = KrakenError::from_kraken_error("EGeneral:Permission denied");
        assert_eq!(err.category(), ErrorCategory::Auth);
    }

    #[test]
    fn from_kraken_error_futures_insufficient_privileges() {
        let err = KrakenError::from_kraken_error("insufficientPrivileges");
        assert_eq!(err.category(), ErrorCategory::Auth);
    }

    #[test]
    fn from_kraken_error_unknown_falls_to_api() {
        let err = KrakenError::from_kraken_error("EGeneral:Unknown order");
        assert_eq!(err.category(), ErrorCategory::Api);
    }

    #[test]
    fn rate_limit_envelope_has_all_fields() {
        let err = KrakenError::RateLimit {
            message: "test".to_string(),
            suggestion: "wait".to_string(),
            retryable: true,
            docs_url: "https://example.com".to_string(),
        };
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "rate_limit");
        assert_eq!(envelope["message"], "test");
        assert_eq!(envelope["suggestion"], "wait");
        assert_eq!(envelope["retryable"], true);
        assert_eq!(envelope["docs_url"], "https://example.com");
    }

    #[test]
    fn non_rate_limit_envelope_has_error_and_message() {
        let err = KrakenError::Auth("bad key".to_string());
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "auth");
        assert!(envelope["message"].as_str().unwrap().contains("bad key"));
        assert!(envelope.get("suggestion").is_none());
    }

    #[test]
    fn the_sent_but_unconfirmed_phase_crosses_typed() {
        // The agent contract must not hang on Display prose: the phase crosses the
        // crate boundary as the typed flag.
        let sent: KrakenError = kraken_core::Error::Unacknowledged.into();
        assert!(matches!(
            sent,
            KrakenError::WebSocket {
                verify_first: true,
                ..
            }
        ));
        let pre_send: KrakenError = kraken_core::Error::Transport("refused".into()).into();
        assert!(matches!(
            pre_send,
            KrakenError::WebSocket {
                verify_first: false,
                ..
            }
        ));
    }

    #[test]
    fn verify_first_surfaces_in_the_websocket_envelope() {
        let sent: KrakenError = kraken_core::Error::Unacknowledged.into();
        let envelope = sent.to_json_envelope();
        assert_eq!(envelope["error"], "websocket");
        assert_eq!(envelope["verify_first"], true);

        let pre_send: KrakenError = kraken_core::Error::Transport("refused".into()).into();
        assert!(
            pre_send.to_json_envelope().get("verify_first").is_none(),
            "pre-send failures make no claim"
        );
    }

    /// reqwest's own Display says only "builder error" or "error sending
    /// request"; what went wrong is on the source chain.
    #[tokio::test]
    async fn a_reqwest_error_message_names_its_cause() {
        let err = reqwest::Client::builder()
            .build()
            .unwrap()
            .get("no-scheme")
            .send()
            .await
            .unwrap_err();
        let cause = std::error::Error::source(&err)
            .expect("a builder error carries its cause")
            .to_string();

        let message = KrakenError::from(err).to_string();

        assert!(message.contains(&cause), "{message}");
    }
}
