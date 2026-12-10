use kraken_contract::tool::ToolName;
use std::fmt::Display;

/// A value a request carries, bound to the one header that names it.
pub(crate) trait Header: Display {
    /// Request logs extract the value by this name: renaming it breaks every
    /// query on it.
    const NAME: &'static str;
}

/// `value` as the name-value pair a transport sends.
pub(crate) fn pair<H: Header>(value: &H) -> (String, String) {
    (H::NAME.to_owned(), value.to_string())
}

/// The catalog's tool name, so request logs join the published catalog.
impl Header for ToolName {
    const NAME: &'static str = "X-Kraken-Command";
}
