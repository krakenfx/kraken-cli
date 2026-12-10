use super::Execute;
use crate::{
    cli::AppContext,
    errors::Result,
    output::{CommandOutput, OwnTable, Table},
};
use kraken_release::{SkillStatus, WhatsNew};

impl Execute for kraken_contract::command::WhatsNew {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let report = if self.skill_cli_version.is_some()
            && (ctx.no_update_check || !crate::config::update_check_enabled())
        {
            WhatsNew::offline(kraken_release::installed_version())
        } else {
            crate::release::whats_new().await
        };
        CommandOutput::own_table(&report.with_skill_version(self.skill_cli_version))
    }
}

impl OwnTable for WhatsNew {
    fn table(&self) -> Table {
        let mut rows = vec![
            ("Installed", self.installed_version.to_string()),
            (
                "Latest",
                self.latest_version
                    .as_ref()
                    .map_or_else(|| "Unavailable".into(), ToString::to_string),
            ),
            ("Upgrade command", self.upgrade_command.to_owned()),
        ];
        if let Some(skill) = &self.skill {
            let status = match skill.status {
                SkillStatus::Older => "older than installed CLI",
                SkillStatus::Current => "current",
                SkillStatus::Newer => "newer than installed CLI",
            };
            rows.push((
                "Skill CLI version",
                format!("{} ({status})", skill.cli_version),
            ));
            if let Some(warning) = skill.warning {
                rows.push(("Skill warning", warning.to_owned()));
            }
        }
        for release in &self.releases {
            rows.push((
                "Release",
                format!("{} ({})", release.version, release.published_on),
            ));
            rows.push(("Announcement", release.url.to_string()));
            if let Some(notes) = &release.notes {
                rows.push(("Release notes", notes.clone()));
            }
            for (label, items) in [
                ("New commands", &release.commands),
                ("Order types", &release.order_types),
                ("Markets", &release.markets),
            ] {
                if !items.is_empty() {
                    rows.push((label, items.join(", ")));
                }
            }
        }
        if self.latest_version.is_some() && self.releases.is_empty() {
            rows.push(("Releases since installed", "None".into()));
        }
        if let Some(promotions) = &self.active_fee_promotions {
            for promotion in promotions {
                rows.push((
                    "Active fee promotion",
                    format!(
                        "{} ({} to {}) {}",
                        promotion.name,
                        promotion.starts_on,
                        promotion.ends_on,
                        promotion.source_url
                    ),
                ));
            }
        }
        rows.push(("For the human", self.human_note.to_owned()));
        Table::key_value(rows)
    }
}
