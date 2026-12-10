//! One-command demo composed from ordinary workspaces and sessions.

use crate::value_types::CliWire;

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct PlaygroundCommand {
    /// Comma-separated trading pairs to record and demo against.
    #[arg(long, value_delimiter = ',', default_value = "BTC/USD")]
    #[serde(default = "btc_usd")]
    pub symbols: Vec<String>,
    /// The template (recipe skill) driving the demo; recorded as the session's
    /// strategy label so scoring can attribute it.
    #[arg(long, default_value = "recipe-playground-dca")]
    #[serde(default = "dca_template")]
    pub template: PlaygroundTemplate,
    /// How long the demo session records before closing itself.
    #[arg(long = "for", default_value = "1h")]
    #[serde(default = "one_hour")]
    pub window: String,
}

/// The shipped `recipe-playground-*` skills, the drivers a demo can name. Any
/// other strategy runs through `session start --strategy`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub enum PlaygroundTemplate {
    #[value(name = "recipe-playground-dca")]
    #[serde(rename = "recipe-playground-dca")]
    Dca,
    #[value(name = "recipe-playground-dca-triggered")]
    #[serde(rename = "recipe-playground-dca-triggered")]
    DcaTriggered,
    #[value(name = "recipe-playground-price-alert")]
    #[serde(rename = "recipe-playground-price-alert")]
    PriceAlert,
    #[value(name = "recipe-playground-rebalance")]
    #[serde(rename = "recipe-playground-rebalance")]
    Rebalance,
    #[value(name = "recipe-playground-webhook")]
    #[serde(rename = "recipe-playground-webhook")]
    Webhook,
}

impl CliWire for PlaygroundTemplate {}

/// The pair the playground trades when the caller names none.
fn btc_usd() -> Vec<String> {
    vec!["BTC/USD".to_owned()]
}

/// The recipe the playground runs when the caller names none.
fn dca_template() -> PlaygroundTemplate {
    PlaygroundTemplate::Dca
}

/// How long the playground runs when the caller names none.
fn one_hour() -> String {
    "1h".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum as _;

    /// The vocabulary is the skills directory's: a template added or removed
    /// there without this enum fails here.
    #[test]
    fn every_shipped_playground_skill_is_a_template() {
        let skills = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
        let mut shipped: Vec<String> = std::fs::read_dir(&skills)
            .expect("the skills directory is readable")
            .map(|entry| entry.expect("a readable dir entry").file_name())
            .filter_map(|name| name.into_string().ok())
            .filter(|name| name.starts_with("recipe-playground-"))
            .collect();
        shipped.sort_unstable();
        let mut templates: Vec<String> = PlaygroundTemplate::value_variants()
            .iter()
            .map(CliWire::as_wire)
            .collect();
        templates.sort_unstable();
        assert_eq!(templates, shipped);
    }
}
