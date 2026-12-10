//! The feedback ingest. It is not a Kraken API: no key reaches it, but its
//! requests name the client like every other.

use crate::errors::{KrakenError, Result};
use kraken_rest::{ClientOptions, Transport};
use std::time::Duration;

const UPLOAD_TIMEOUT: Duration = Duration::from_secs(10);

/// Characters of a non-JSON error body kept in the refusal.
const ERROR_BODY_CHARS: usize = 200;

/// Where feedback goes, on a client with the venues' TLS policy and identity.
pub(crate) struct FeedbackIngest {
    endpoint: String,
    http: reqwest::Client,
}

impl FeedbackIngest {
    pub(super) fn new(endpoint: String, options: &ClientOptions) -> Result<Self> {
        let http = Transport::http_with_timeout(options, UPLOAD_TIMEOUT)
            .map_err(|e| KrakenError::Network(format!("Failed to build HTTP client: {e}")))?;
        Ok(Self { endpoint, http })
    }

    /// Fail-closed and sent once: a retry would spend the ingest's rate limit.
    pub(crate) async fn upload(&self, payload: &serde_json::Value) -> Result<()> {
        let request = self.http.post(&self.endpoint);
        let response = request.json(payload).send().await.map_err(|e| {
            KrakenError::Network(format!(
                "failed to upload feedback to {}: {e}. Check network connectivity and try again.",
                self.endpoint
            ))
        })?;

        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body_text = response.text().await.unwrap_or_else(|error| {
            tracing::debug!(%error, "could not read the feedback refusal's body");
            String::new()
        });

        let detail = detail_suffix(error_detail(&body_text));
        let msg = match status.as_u16() {
            413 => format!("feedback upload rejected: body too large (413){detail}"),
            429 => {
                let retry = retry_after
                    .map(|s| format!("; retry after {s}s"))
                    .unwrap_or_default();
                format!("feedback upload rate limited (429){retry}{detail}")
            }
            400..=499 => format!("feedback upload rejected by server ({status}){detail}"),
            _ => format!("feedback upload failed with server error ({status}){detail}"),
        };
        Err(KrakenError::Network(msg))
    }
}

/// The ingest's `{"error": …}` reason, else the start of the body.
fn error_detail(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(err) = v.get("error").and_then(|e| e.as_str())
    {
        return Some(err.to_string());
    }
    Some(trimmed.chars().take(ERROR_BODY_CHARS).collect())
}

fn detail_suffix(detail: Option<String>) -> String {
    match detail {
        Some(d) => format!(": {d}"),
        None => String::new(),
    }
}
