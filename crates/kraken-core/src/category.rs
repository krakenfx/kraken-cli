//! The stable `error` code every failure envelope publishes. Each crate's error
//! names its own [`ErrorCategory`], so the binary keeps no second table that
//! can drift from it.

use strum::{Display, EnumIter};

/// An envelope's `error` field. The `Display` strings are a published
/// contract: agents route retries on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumIter, serde_with::SerializeDisplay)]
#[strum(serialize_all = "snake_case")]
pub enum ErrorCategory {
    Api,
    Auth,
    Network,
    RateLimit,
    Validation,
    Config,
    // snake_case would render "web_socket"; the envelope code is "websocket".
    #[strum(to_string = "websocket")]
    WebSocket,
    Io,
    Timeout,
    Parse,
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for ErrorCategory {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ErrorCategory".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        use strum::IntoEnumIterator as _;
        schemars::json_schema!({"type": "string", "enum": Self::iter().collect::<Vec<_>>()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::IntoEnumIterator;

    /// A new category must be added here deliberately, with its wire string.
    #[test]
    fn category_codes_match_the_envelope_contract() {
        let codes: Vec<String> = ErrorCategory::iter().map(|c| c.to_string()).collect();
        assert_eq!(
            codes,
            [
                "api",
                "auth",
                "network",
                "rate_limit",
                "validation",
                "config",
                "websocket",
                "io",
                "timeout",
                "parse",
            ]
        );
        #[cfg(feature = "schema")]
        assert_eq!(
            schemars::schema_for!(ErrorCategory).as_value()["enum"],
            serde_json::json!(codes)
        );
    }
}
