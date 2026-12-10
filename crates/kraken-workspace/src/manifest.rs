//! Durable workspace account contracts.
//!
//! Additive fields remain forward-compatible; major layout changes do not.

use chrono::{DateTime, Utc};
use kraken_paper::spot::FeeRates;
use kraken_types::current_code;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

/// A stored allow-list in today's canonical form, so an entry written while a
/// pair had another name (`XDG/USD`) still allows its market. An entry that no
/// longer parses stays as written: it can only refuse.
fn current_pairs<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<String>>, D::Error> {
    Ok(Option::<Vec<String>>::deserialize(d)?.map(|stored| {
        let mut pairs: Vec<String> = stored
            .into_iter()
            .map(|pair| crate::policy::canonical_pair(&pair).unwrap_or(pair))
            .collect();
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    }))
}

/// Manifest schema version; compatibility is MAJOR-only (see
/// [`is_compatible`]).
pub const WORKSPACE_VERSION: &str = "1.0";
/// Named explicitly to distinguish the workspace contract from `session.json`.
pub const WORKSPACE_FILE: &str = "workspace.json";
/// One journal spans both modes, so its name remains mode-neutral.
pub const JOURNAL_FILE: &str = "journal.jsonl";

/// The workspace decision log: `--reason` rationales keyed by order id.
pub const DECISIONS_FILE: &str = "decisions.jsonl";

/// Which backend the account's trading verbs execute against.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display, strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
pub enum WorkspaceMode {
    /// Simulated fills from the event-sourced engine, live market data.
    Paper,
    /// Real orders attributed to this workspace through the configured account.
    Live,
}

/// The durable description of a workspace account.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceManifest {
    /// Contract schema version; a differing MAJOR is incompatible.
    #[serde(default = "default_workspace_version")]
    pub workspace_version: String,
    /// CLI version that wrote the contract.
    pub cli_version: String,
    /// The workspace name (its directory under `workspaces/`).
    pub name: String,
    /// Starting capital. In live mode this is the allocation: the CLI refuses
    /// spending beyond what the allocation ledger holds, but the venue
    /// enforces none of it.
    /// Digit-exact on the wire.
    #[serde(with = "rust_decimal::serde::str")]
    pub capital: Decimal,
    /// Quote currency the capital is denominated in.
    #[serde(deserialize_with = "current_code")]
    pub currency: String,
    pub mode: WorkspaceMode,
    /// 0.5.x wrote one `fee_rate`, read as both rates.
    #[serde(flatten)]
    pub fees: FeeRates,
    #[serde(with = "rust_decimal::serde::str")]
    pub slippage_rate: Decimal,
    /// Account permission policy: `None` = unrestricted, empty = deny-all
    /// (the paper analogue of live API-key pair permissions).
    #[serde(default, deserialize_with = "current_pairs")]
    pub allowed_pairs: Option<Vec<String>>,
    /// Instant the account was created and funded.
    pub created_at: DateTime<Utc>,
}

impl WorkspaceManifest {
    /// The honest refusal for a command this workspace's mode cannot run.
    pub fn unsupported(&self, what: impl Into<String>) -> crate::WorkspaceError {
        let (what, workspace) = (what.into(), self.name.clone());
        match self.mode {
            WorkspaceMode::Paper => crate::WorkspaceError::NoPaperEquivalent { what, workspace },
            WorkspaceMode::Live => crate::WorkspaceError::NotInLiveWorkspace { what, workspace },
        }
    }
}

fn default_workspace_version() -> String {
    WORKSPACE_VERSION.to_string()
}

/// MAJOR-only compatibility: additive fields never bump it; a layout change
/// this build cannot read does.
pub fn is_compatible(found: &str) -> bool {
    fn major(version: &str) -> Option<&str> {
        version.split('.').next()
    }
    major(found) == major(WORKSPACE_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_is_major_only() {
        assert!(is_compatible("1.0"));
        assert!(is_compatible("1.7"));
        assert!(!is_compatible("2.0"));
    }

    fn manifest(mode: WorkspaceMode) -> WorkspaceManifest {
        WorkspaceManifest {
            workspace_version: WORKSPACE_VERSION.to_string(),
            cli_version: "0.0.0".into(),
            name: "w1".into(),
            capital: Decimal::ONE_HUNDRED,
            currency: "USD".into(),
            mode,
            fees: FeeRates::flat(kraken_paper::Rate::ZERO),
            slippage_rate: Decimal::ZERO,
            allowed_pairs: None,
            created_at: Utc::now(),
        }
    }

    /// Regression: a workspace created with `--currency XDG` before `XDG` read
    /// as `DOGE` named a currency its journal no longer books.
    #[test]
    fn a_stored_currency_reads_under_todays_code() {
        let mut stored = serde_json::to_value(manifest(WorkspaceMode::Paper)).unwrap();
        stored["currency"] = "XDG".into();
        let read: WorkspaceManifest = serde_json::from_value(stored).unwrap();
        assert_eq!(read.currency, "DOGE");
    }

    /// Regression: a live workspace was told to promote itself.
    #[test]
    fn a_live_workspace_refuses_without_offering_promotion() {
        let refusal = manifest(WorkspaceMode::Live).unsupported("wallet-transfer");
        assert!(
            matches!(refusal, crate::WorkspaceError::NotInLiveWorkspace { .. }),
            "{refusal}"
        );
        let refusal = manifest(WorkspaceMode::Paper).unsupported("wallet-transfer");
        assert!(
            matches!(refusal, crate::WorkspaceError::NoPaperEquivalent { .. }),
            "{refusal}"
        );
    }
}
