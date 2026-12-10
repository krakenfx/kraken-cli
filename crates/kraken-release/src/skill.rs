use schemars::JsonSchema;
use semver::Version;
use serde::Serialize;
use std::cmp::Ordering;

/// Compares the release that shipped the active skill with the local CLI.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SkillCompatibility {
    pub cli_version: Version,
    pub status: SkillStatus,
    /// Present only when the active skill predates the local CLI.
    pub warning: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillStatus {
    Older,
    Current,
    Newer,
}

impl SkillCompatibility {
    pub(super) fn new(cli_version: Version, installed: &Version) -> Self {
        let status = match cli_version.cmp_precedence(installed) {
            Ordering::Less => SkillStatus::Older,
            Ordering::Equal => SkillStatus::Current,
            Ordering::Greater => SkillStatus::Newer,
        };
        Self {
            cli_version,
            status,
            warning: (status == SkillStatus::Older).then_some(
                "Refresh this skill from the kraken-cli release matching the installed CLI.",
            ),
        }
    }
}
