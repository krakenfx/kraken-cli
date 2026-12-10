//! Version-aware discovery from the public Kraken CLI release announcements.

mod notes;
pub mod update;

use chrono::{DateTime, NaiveDate, Utc};
use schemars::JsonSchema;
use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

mod skill;
pub use skill::{SkillCompatibility, SkillStatus};

// Leave headroom for callers' envelopes. Escaping can make the JSON
// substantially larger than the source Markdown.
const MAX_REPORT_BYTES: usize = 128 * 1024;

// Agents read the report, so neither note asks for a GitHub star.
const HUMAN_NOTE: &str = "Send feedback: `kraken feedback --help` shows how.";
const PARTIAL_NOTE: &str = "Some release details did not fit. Read the full announcements at https://github.com/krakenfx/kraken-cli/releases.";

/// A machine-readable summary for the installed CLI, including offline use.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WhatsNew {
    pub installed_version: Version,
    /// Latest published stable version, or null when unknown.
    pub latest_version: Option<Version>,
    /// The published installer command. The human chooses whether to run it.
    pub upgrade_command: &'static str,
    /// Published stable releases newer than the installed version, newest
    /// first. For very large histories, follow the release links for details.
    pub releases: Vec<Release>,
    /// Active offers with explicit UTC dates and public terms in an
    /// announcement. Null when no active offer is reported.
    pub active_fee_promotions: Option<Vec<FeePromotion>>,
    /// True when the report's size limit omitted releases, notes, structured
    /// changes or promotions. The GitHub announcements contain the full
    /// details.
    pub details_omitted: bool,
    pub human_note: &'static str,
    /// Compatibility of the active skill with the installed CLI, or null when
    /// the caller supplied no skill version stamp.
    pub skill: Option<SkillCompatibility>,
}

/// A release and the details explicitly listed in its announcement.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Release {
    pub version: Version,
    pub published_on: NaiveDate,
    /// Public GitHub release page.
    pub url: Url,
    /// Published Markdown notes, or null when absent or too large to include.
    /// The release URL always links to the complete announcement.
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order_types: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub markets: Vec<String>,
}

/// Calendar dates are inclusive and use UTC.
#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct FeePromotion {
    pub name: String,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    /// Published terms for this offer.
    pub source_url: Url,
}

/// Fields consumed from the public GitHub Releases API.
#[derive(Debug, Deserialize)]
pub struct GitHubRelease {
    tag_name: String,
    html_url: Url,
    published_at: Option<DateTime<Utc>>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
}

impl GitHubRelease {
    fn published(self, today: NaiveDate) -> Option<(Release, Vec<FeePromotion>)> {
        let published_on = self.published_at?.date_naive();
        if self.draft || self.prerelease || published_on > today {
            return None;
        }
        let version =
            Version::parse(self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name)).ok()?;
        if !version.pre.is_empty()
            || self.html_url.as_str()
                != format!(
                    "https://github.com/krakenfx/kraken-cli/releases/tag/{}",
                    self.tag_name
                )
        {
            return None;
        }
        let parsed = notes::Announcement::read(self.body.unwrap_or_default());
        let release = Release {
            version,
            published_on,
            url: self.html_url,
            notes: parsed.text,
            commands: parsed.commands,
            order_types: parsed.order_types,
            markets: parsed.markets,
        };
        Some((release, parsed.promotions))
    }
}

/// All three front ends ship in the same versioned workspace.
#[expect(
    clippy::expect_used,
    reason = "Cargo validates the package version as SemVer"
)]
pub fn installed_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version")
}

impl WhatsNew {
    /// Compare the active skill against the installed CLI, including offline.
    #[must_use]
    pub fn with_skill_version(mut self, version: Option<Version>) -> Self {
        self.skill =
            version.map(|version| SkillCompatibility::new(version, &self.installed_version));
        self
    }

    pub fn offline(installed: Version) -> Self {
        Self {
            installed_version: installed,
            latest_version: None,
            upgrade_command: "curl --proto '=https' --tlsv1.2 -LsSf https://github.com/krakenfx/kraken-cli/releases/latest/download/kraken-cli-installer.sh | sh",
            releases: Vec::new(),
            active_fee_promotions: None,
            details_omitted: false,
            human_note: HUMAN_NOTE,
            skill: None,
        }
    }

    /// Report stable releases and active offers as of a UTC date.
    #[must_use]
    pub fn from_announcements(
        installed: Version,
        today: NaiveDate,
        announcements: Vec<GitHubRelease>,
    ) -> Self {
        let mut releases = Vec::new();
        let mut active = Vec::new();
        for (release, offers) in announcements.into_iter().filter_map(|r| r.published(today)) {
            releases.push(release);
            for offer in offers {
                if offer.starts_on <= today && today <= offer.ends_on && !active.contains(&offer) {
                    active.push(offer);
                }
            }
        }
        releases.sort_by(|a, b| b.version.cmp_precedence(&a.version));
        releases.dedup_by(|a, b| a.version.cmp_precedence(&b.version).is_eq());
        let latest_version = releases.first().map(|r| r.version.clone());
        releases.retain(|r| r.version.cmp_precedence(&installed).is_gt());
        let report = Self {
            latest_version,
            ..Self::offline(installed)
        };
        report.with_release_details(releases, active)
    }

    fn with_release_details(mut self, releases: Vec<Release>, offers: Vec<FeePromotion>) -> Self {
        let mut remaining = MAX_REPORT_BYTES.saturating_sub(json_bytes(&self) + PARTIAL_NOTE.len());
        let mut fits = |bytes| match remaining.checked_sub(bytes) {
            Some(left) => {
                remaining = left;
                true
            }
            None => false,
        };

        // Reserve each version's link before spending space on any release body.
        for release in &releases {
            let summary = Release {
                version: release.version.clone(),
                published_on: release.published_on,
                url: release.url.clone(),
                notes: None,
                commands: Vec::new(),
                order_types: Vec::new(),
                markets: Vec::new(),
            };
            if !fits(json_bytes(&summary) + 1) {
                self.details_omitted = true;
                break;
            }
            self.releases.push(summary);
        }
        for offer in offers {
            if fits(json_bytes(&offer) + 1) {
                self.active_fee_promotions
                    .get_or_insert_default()
                    .push(offer);
            } else {
                self.details_omitted = true;
            }
        }
        // Structured changes from every version take priority over optional prose.
        let mut notes = Vec::with_capacity(self.releases.len());
        for (summary, mut release) in self.releases.iter_mut().zip(releases) {
            notes.push(release.notes.take());
            if fits(json_bytes(&release) - json_bytes(summary)) {
                *summary = release;
            } else {
                self.details_omitted = true;
            }
        }
        for (summary, notes) in self.releases.iter_mut().zip(notes) {
            if let Some(notes) = notes {
                if fits(json_bytes(&notes)) {
                    summary.notes = Some(notes);
                } else {
                    self.details_omitted = true;
                }
            }
        }
        if self.details_omitted {
            self.human_note = PARTIAL_NOTE;
        }
        self
    }
}

fn json_bytes(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(MAX_REPORT_BYTES + 1, |json| json.len())
}

#[cfg(test)]
mod star_ask;
#[cfg(test)]
mod tests;
