//! Weekly release notice policy, independent of storage and transport.

use chrono::{DateTime, TimeDelta, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Deserialize, Serialize)]
pub struct ReleaseCheck {
    pub checked_at: DateTime<Utc>,
    pub latest_version: Option<Version>,
}

impl ReleaseCheck {
    /// A failed or interrupted attempt consumes the same weekly allowance as a
    /// successful one.
    pub fn attempted(checked_at: DateTime<Utc>) -> Self {
        Self {
            checked_at,
            latest_version: None,
        }
    }

    pub fn fresh_at(&self, now: DateTime<Utc>) -> bool {
        let age = now - self.checked_at;
        (TimeDelta::zero()..TimeDelta::weeks(1)).contains(&age)
    }

    pub fn notice(&self, installed: Version) -> Option<UpdateNotice> {
        let latest = self.latest_version.as_ref()?;
        (latest.pre.is_empty() && latest.cmp_precedence(&installed).is_gt()).then(|| UpdateNotice {
            installed,
            latest: latest.clone(),
        })
    }

    /// The GitHub latest release wire shape. Drafts and prereleases cannot
    /// trigger a stable upgrade.
    pub fn with_github_release(mut self, bytes: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Release {
            tag_name: String,
            draft: bool,
            prerelease: bool,
        }
        let release: Release = serde_json::from_slice(bytes).ok()?;
        // A tag is displayed on a single terminal line and stored in a small local
        // cache.
        if release.tag_name.len() > 255 {
            return None;
        }
        let version = Version::parse(
            release
                .tag_name
                .strip_prefix('v')
                .unwrap_or(&release.tag_name),
        )
        .ok()?;
        if release.draft || release.prerelease || !version.pre.is_empty() {
            return None;
        }
        self.latest_version = Some(version);
        Some(self)
    }
}

/// The command that explains what a newer release changes.
pub const DETAILS_COMMAND: &str = "kraken whats-new";

#[derive(Debug)]
pub struct UpdateNotice {
    installed: Version,
    latest: Version,
}

impl UpdateNotice {
    #[must_use]
    pub fn installed(&self) -> &Version {
        &self.installed
    }

    #[must_use]
    pub fn latest(&self) -> &Version {
        &self.latest
    }
}

impl fmt::Display for UpdateNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Kraken CLI {} is available (installed {}). Run {DETAILS_COMMAND} for details.",
            self.latest, self.installed
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_attempt_is_fresh_for_exactly_seven_days() {
        let now = Utc::now();
        let attempt = ReleaseCheck::attempted(now);
        assert!(attempt.fresh_at(now + TimeDelta::hours(24)));
        assert!(attempt.fresh_at(now + TimeDelta::days(7) - TimeDelta::seconds(1)));
        assert!(!attempt.fresh_at(now + TimeDelta::days(7)));
        assert!(!attempt.fresh_at(now - TimeDelta::seconds(1)));
        assert!(attempt.notice(Version::new(0, 1, 0)).is_none());
    }

    #[test]
    fn only_a_newer_published_stable_tag_is_announced() {
        for (tag, draft, prerelease, valid) in [
            ("v1.10.0", false, false, true),
            ("1.10.0", false, false, true),
            ("v1.10.0", true, false, false),
            ("v1.10.0", false, true, false),
            ("v1.10.0-rc.1", false, false, false),
            ("main", false, false, false),
        ] {
            let wire = serde_json::json!({"tag_name":tag,"draft":draft,"prerelease":prerelease});
            let result = ReleaseCheck::attempted(Utc::now())
                .with_github_release(&serde_json::to_vec(&wire).unwrap());
            assert_eq!(result.is_some(), valid);
            if let Some(check) = result {
                assert!(check.notice(Version::new(1, 2, 0)).is_some());
                assert!(check.notice(Version::new(1, 10, 0)).is_none());
                assert!(check.notice(Version::new(2, 0, 0)).is_none());
            }
        }
    }
}
