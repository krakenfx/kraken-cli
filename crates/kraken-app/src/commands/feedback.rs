//! `kraken feedback`: capture product feedback from agents and users and upload
//! it to Kraken's ingest endpoint.
//!
//! Bodies stay free-form (`--input-string` / `--input-file`). Soft structure
//! recommendations live in help text only — the submit path never enforces
//! them. Upload is fail-closed: a non-2xx or network error fails the command.

use super::Execute;
use crate::{
    cli::AppContext,
    errors::{KrakenError, Result},
    output::CommandOutput,
    telemetry,
};
use kraken_contract::feedback::{Feedback, MAX_BODY_BYTES};
use serde_json::json;
use std::path::Path;

impl Execute for Feedback {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let body = resolve_body(self.input_string.as_deref(), self.input_file.as_deref())?;
        let llm_model = self
            .llm_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let event_id = telemetry::new_uuid_v4();
        let created_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let cli_version = env!("CARGO_PKG_VERSION").to_string();
        let payload = json!({
            "event_id": event_id,
            "type": self.feedback_type.as_str(),
            "body": body,
            "cli_version": cli_version,
            "instance_id": telemetry::instance_id(),
            "agent_client": telemetry::agent_client(),
            "llm_model": llm_model,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "created_at": created_at,
        });

        ctx.venues.feedback()?.upload(&payload).await?;

        let mut pairs = vec![
            ("Status".into(), "submitted".into()),
            ("EventId".into(), event_id.clone()),
            ("Type".into(), self.feedback_type.as_str().into()),
            ("CliVersion".into(), cli_version.clone()),
        ];
        if let Some(model) = &llm_model {
            pairs.push(("LlmModel".into(), model.clone()));
        }

        let json = json!({
            "status": "submitted",
            "event_id": event_id,
            "type": self.feedback_type.as_str(),
            "cli_version": cli_version,
            "llm_model": llm_model,
            "message": "Feedback submitted to Kraken. Thank you — we use this to improve kraken-cli.",
        });
        Ok(CommandOutput::key_value(pairs, json))
    }
}

fn resolve_body(input_string: Option<&str>, input_file: Option<&Path>) -> Result<String> {
    let raw = match (input_string, input_file) {
        (Some(s), None) => s.to_string(),
        (None, Some(path)) => std::fs::read_to_string(path).map_err(|e| {
            KrakenError::Validation(format!(
                "failed to read --input-file '{}': {e}",
                path.display()
            ))
        })?,
        _ => {
            return Err(KrakenError::Validation(
                "provide exactly one of --input-string or --input-file".into(),
            ));
        }
    };
    let body = raw.trim().to_string();
    if body.is_empty() {
        return Err(KrakenError::Validation(
            "feedback body must not be empty".into(),
        ));
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(KrakenError::Validation(format!(
            "feedback body exceeds the maximum length of {MAX_BODY_BYTES} bytes (got {} bytes \
             after trim)",
            body.len()
        )));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_body() {
        let err = resolve_body(Some("   \n"), None).unwrap_err();
        assert!(err.to_string().contains("must not be empty"));
    }

    #[test]
    fn rejects_oversized_body() {
        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let err = resolve_body(Some(&big), None).unwrap_err();
        assert!(err.to_string().contains("maximum length"));
    }

    #[test]
    fn accepts_max_sized_body() {
        let body = "x".repeat(MAX_BODY_BYTES);
        assert_eq!(
            resolve_body(Some(&body), None).unwrap().len(),
            MAX_BODY_BYTES
        );
    }
}
