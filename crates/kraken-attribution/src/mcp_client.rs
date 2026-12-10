use crate::header::Header;
use std::fmt;

/// A client names itself, so its name is bounded before it reaches a header.
const MAX_LEN: usize = 64;

/// The name an MCP client gave itself at `initialize`, cut down to what a
/// header can carry: lowercase letters, digits and `-._`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpClient(String);

/// The name holds no letter or digit, so it names no client.
#[derive(Debug, thiserror::Error)]
#[error("the MCP client's name has no letter or digit to attribute")]
pub struct UnnamedClient;

impl TryFrom<&str> for McpClient {
    type Error = UnnamedClient;

    fn try_from(name: &str) -> Result<Self, Self::Error> {
        let kept: String = name
            .trim()
            .chars()
            .filter_map(header_char)
            .take(MAX_LEN)
            .collect();
        if kept.chars().any(|c| c.is_ascii_alphanumeric()) {
            Ok(Self(kept))
        } else {
            Err(UnnamedClient)
        }
    }
}

/// Whitespace becomes `-`; anything else outside the kept set is dropped.
fn header_char(c: char) -> Option<char> {
    if c.is_ascii_alphanumeric() {
        Some(c.to_ascii_lowercase())
    } else if matches!(c, '-' | '.' | '_') {
        Some(c)
    } else if c.is_whitespace() {
        Some('-')
    } else {
        None
    }
}

impl fmt::Display for McpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Header for McpClient {
    const NAME: &'static str = "X-Kraken-Mcp-Client";
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn named(name: &str) -> String {
        McpClient::try_from(name).unwrap().to_string()
    }

    #[test]
    fn a_display_name_becomes_one_lowercase_token() {
        assert_eq!(named("Visual Studio Code"), "visual-studio-code");
    }

    #[test]
    fn a_name_cannot_start_another_header_line() {
        assert_eq!(named("claude\r\nX-Evil: 1"), "claude--x-evil-1");
    }

    #[test]
    fn a_name_without_a_letter_or_digit_names_no_client() {
        for name in ["", "  --  ", "🦀"] {
            assert!(McpClient::try_from(name).is_err(), "{name:?}");
        }
    }

    fn is_token_char(c: char) -> bool {
        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '_')
    }

    proptest! {
        #[test]
        fn any_name_is_a_bounded_header_token(name in any::<String>()) {
            if let Ok(client) = McpClient::try_from(name.as_str()) {
                let value = client.to_string();
                prop_assert!(value.len() <= MAX_LEN);
                prop_assert!(value.chars().all(is_token_char));
            }
        }
    }
}
