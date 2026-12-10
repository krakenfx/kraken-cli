use super::*;
use crate::star_ask::asks_for_a_star;
use serde_json::{Value, json};

fn release(tag: &str, body: &str) -> Value {
    json!({
        "tag_name": tag,
        "draft": false,
        "prerelease": false,
        "published_at": "2026-10-29T11:09:03Z",
        "html_url": format!("https://github.com/krakenfx/kraken-cli/releases/tag/{tag}"),
        "body": body,
        "assets": [],
    })
}

fn report(installed: &str, releases: Value) -> WhatsNew {
    WhatsNew::from_announcements(
        Version::parse(installed).unwrap(),
        "2026-11-25".parse().unwrap(),
        serde_json::from_value(releases).unwrap(),
    )
}

#[test]
fn long_histories_keep_newest_notes_all_release_links_and_active_offers() {
    let body = format!(
        "### New commands\n\n- `kraken fees`\n\n### Fee promotions\n\n- [Offer](https://example.com/terms) (2026-11-01 to 2026-11-30)\n\n### Notes\n\n{}",
        "\"\\".repeat(12_000)
    );
    let releases = (0..8)
        .map(|i| release(&format!("v1.0.{i}"), &body))
        .collect();
    let result = report("0.1.0", Value::Array(releases));
    assert!(serde_json::to_vec(&result).unwrap().len() <= MAX_REPORT_BYTES);
    assert_eq!(result.releases.len(), 8);
    assert_eq!(result.releases[0].notes.as_deref(), Some(body.as_str()));
    assert!(result.releases[7].notes.is_none());
    assert!(result.releases[7].url.as_str().ends_with("/v1.0.0"));
    assert_eq!(result.releases[7].commands, ["kraken fees"]);
    assert_eq!(result.active_fee_promotions.unwrap()[0].name, "Offer");
    assert!(result.details_omitted);
    assert!(result.human_note.contains("full announcements"));
}

#[test]
fn structured_changes_across_versions_take_priority_over_release_prose() {
    let commands: Vec<_> = (0..150).map(|n| format!("kraken command-{n}")).collect();
    let mut oldest = String::from("### New commands\n");
    for command in &commands {
        oldest.push_str(&format!("\n- `{command}`"));
    }
    let result = report(
        "0.3.2",
        json!([
            release("v1.0.3", &"a".repeat(60 * 1024)),
            release("v1.0.2", &"b".repeat(58 * 1024)),
            release("v1.0.1", &"c".repeat(8 * 1024)),
            release("v1.0.0", &oldest),
        ]),
    );
    assert_eq!(result.releases[3].commands, commands);
    assert!(result.details_omitted);
}

#[test]
fn oversized_structured_labels_still_leave_a_usable_release_summary() {
    let body = format!("### New commands\n\n- `{}`", "x".repeat(MAX_REPORT_BYTES));
    let result = report("0.1.0", json!([release("v1.0.0", &body)]));
    assert!(serde_json::to_vec(&result).unwrap().len() <= MAX_REPORT_BYTES);
    assert_eq!(result.latest_version, Some(Version::new(1, 0, 0)));
    assert!(result.releases[0].url.as_str().ends_with("/v1.0.0"));
    assert!(result.releases[0].notes.is_none());
    assert!(result.releases[0].commands.is_empty());
    assert!(result.details_omitted);
}

#[test]
fn the_active_skill_is_compared_offline_using_semver_precedence() {
    let installed = Version::new(1, 10, 0);
    assert!(
        WhatsNew::offline(installed.clone())
            .with_skill_version(None)
            .skill
            .is_none()
    );
    for (stamp, expected) in [
        ("1.9.9", SkillStatus::Older),
        ("1.10.0-rc.1", SkillStatus::Older),
        ("1.10.0+local", SkillStatus::Current),
        ("1.11.0", SkillStatus::Newer),
    ] {
        let version = Version::parse(stamp).unwrap();
        let skill = WhatsNew::offline(installed.clone())
            .with_skill_version(Some(version.clone()))
            .skill
            .unwrap();
        assert_eq!(skill.cli_version, version);
        assert_eq!(skill.status, expected);
        assert_eq!(skill.warning.is_some(), expected == SkillStatus::Older);
    }
}

#[test]
fn only_published_stable_semvers_reach_the_report_in_version_order() {
    let mut draft = release("v2.2.0", "draft");
    draft["draft"] = true.into();
    draft["published_at"] = Value::Null;
    let mut pre = release("v2.3.0", "pre");
    pre["prerelease"] = true.into();
    let mut future = release("v2.4.0", "");
    future["published_at"] = "2026-12-01T00:00:00Z".into();
    let mut other = release("v2.5.0", "");
    other["html_url"] = "https://example.com/".into();
    let releases = json!([
        release("v1.2.0", ""),
        release("v1.4.0", ""),
        release("v1.10.0", "notes"),
        release("v2.0.0-rc.1", ""),
        release("nightly", ""),
        release("vv2.0.0", ""),
        draft,
        pre,
        future,
        other,
    ]);
    let result = report("1.2.0+local", releases.clone());
    assert!(!result.details_omitted);
    assert_eq!(result.latest_version, Some(Version::new(1, 10, 0)));
    assert_eq!(
        result
            .releases
            .iter()
            .map(|r| r.version.to_string())
            .collect::<Vec<_>>(),
        ["1.10.0", "1.4.0"]
    );
    let latest = &result.releases[0];
    assert_eq!(latest.notes.as_deref(), Some("notes"));
    assert_eq!(latest.published_on.to_string(), "2026-10-29");
    assert_eq!(
        latest.url.as_str(),
        "https://github.com/krakenfx/kraken-cli/releases/tag/v1.10.0"
    );
    let current = report("1.10.0", releases);
    assert_eq!(current.latest_version, result.latest_version);
    assert!(current.releases.is_empty());
}

#[test]
fn documentation_mentions_stay_in_the_notes_and_never_become_new_commands() {
    let body = "## Release Notes\r\n\r\nPatch release: documentation. Commands, flags and output \
                are unchanged.\r\n\r\n- The README shows `kraken auth login` and \
                `query-orders`.\r\n\r\n## Install kraken-cli 0.5.1\n\ncurl install | sh";
    let json = serde_json::to_value(report("0.5.0", json!([release("v0.5.1", body)]))).unwrap();
    let item = &json["releases"][0];
    assert_eq!(
        item["notes"],
        "Patch release: documentation. Commands, flags and output are unchanged.\n\n- The README \
         shows `kraken auth login` and `query-orders`."
    );
    for field in ["commands", "order_types", "markets"] {
        assert!(item.get(field).is_none());
    }
    assert!(json["active_fee_promotions"].is_null());
}

#[test]
fn the_first_command_column_matches_githubs_published_table() {
    let body = r#"## Release Notes

### New commands

| Command                                 | What it does                |
|-----------------------------------------|-----------------------------|
| `kraken auth login`                     | Like `kraken auth set`      |
| `kraken recipe create\|list\|show\|run` | Package or run a recipe     |
| `kraken-mcp`, `kraken-shell`            | The two front-ends          |

### Changed commands

- `kraken feedback`

### New markets

- `ETH/USD` — added for this test.
- BTC/USD

### New order types

| Order type | Description |
| --- | --- |
| trailing-stop | `market` is also mentioned here |
"#;
    let item = &report("0.4.1", json!([release("v0.5.0", body)])).releases[0];
    assert_eq!(
        item.commands,
        [
            "kraken auth login",
            "kraken recipe create|list|show|run",
            "kraken-mcp",
            "kraken-shell"
        ]
    );
    assert_eq!(item.markets, ["ETH/USD", "BTC/USD"]);
    assert_eq!(item.order_types, ["trailing-stop"]);
    assert!(
        item.notes
            .as_ref()
            .unwrap()
            .contains("### Changed commands")
    );
}

#[test]
fn example_headings_nested_lists_and_terminal_controls_cannot_supply_release_facts() {
    let body = "Announcement\x1b[31m\n\n~~~md\n### New commands\n- `kraken made-up`\n## Install \
                kraken-cli 9\n~~~\n\n> ### New markets\n> - ETH/USD\n\n### New commands\n- \
                `kraken fees`\n  - `kraken example`\n\nExample only: `kraken what`.\n\n| \
                Description | Command |\n| --- | --- |\n| reference | `kraken other` |";
    let item = &report("0.5.0", json!([release("v0.5.1", body)])).releases[0];
    assert_eq!(item.commands, ["kraken fees"]);
    assert!(item.markets.is_empty());
    let notes = item.notes.as_ref().unwrap();
    assert!(!notes.contains('\x1b'));
    assert!(notes.contains("reference"));
}

#[test]
fn prose_inside_an_explicit_section_is_not_a_structured_label() {
    let body = "### New commands\n- kraken may add a command later\n- See `kraken auth test` for \
                usage.\n- kraken fees\n\n### New markets\n- We are considering ETH/EUR next \
                year.\n- BTC/USD\n\n### New order types\n- Status is still under review.\n- \
                stop-loss";
    let item = &report("0.4.1", json!([release("v0.5.0", body)])).releases[0];
    assert_eq!(item.commands, ["kraken fees"]);
    assert_eq!(item.markets, ["BTC/USD"]);
    assert_eq!(item.order_types, ["stop-loss"]);
}

#[test]
fn historical_announcements_keep_the_permalink_when_no_editorial_notes_exist() {
    for body in [
        "",
        "## Install kraken-cli 0.3.2\n\ninstaller\n\n## Download kraken-cli 0.3.2\narchives",
    ] {
        let result = report("0.3.1", json!([release("v0.3.2", body)]));
        assert!(result.releases[0].notes.is_none());
        assert!(result.releases[0].url.path().ends_with("/v0.3.2"));
    }
}

#[test]
fn active_offers_need_published_terms_and_dates_even_on_an_existing_install() {
    let body = r#"### Fee promotions

- [Day offer](https://www.kraken.com/terms) (2026-11-25 to 2026-11-25)
- [Expired](https://www.kraken.com/terms) (2026-11-01 to 2026-11-24)
- [Future](https://www.kraken.com/terms) (2026-11-26 to 2026-12-01)
- [No public terms](http://example.com/terms) (2026-11-01 to 2026-12-01)
- See Kraken.com for seasonal offers.
"#;
    let entry = release("v0.5.1", body);
    let result = report("0.5.1", json!([entry]));
    assert!(result.releases.is_empty());
    let offers = result.active_fee_promotions.unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].name, "Day offer");
    assert_eq!(
        offers[0].source_url.as_str(),
        "https://www.kraken.com/terms"
    );
    assert!(
        report(
            "0.5.1",
            json!([release("v0.5.1", "Fee offers may be available")])
        )
        .active_fee_promotions
        .is_none()
    );
}

#[test]
fn no_human_note_asks_for_a_star() {
    for note in [HUMAN_NOTE, PARTIAL_NOTE] {
        assert!(!asks_for_a_star(note), "{note}");
    }
}

#[test]
fn the_star_matcher_catches_every_inflection_and_the_emoji() {
    for text in ["Star us", "STARS", "starred it", "starring", "a ⭐", "🌟"] {
        assert!(asks_for_a_star(text), "{text}");
    }
}

#[test]
fn the_star_matcher_skips_words_that_only_contain_star() {
    for text in ["start", "restart", "Stardust", "mustard", "starter kit"] {
        assert!(!asks_for_a_star(text), "{text}");
    }
}

#[test]
fn offline_report_keeps_only_local_facts_and_fixed_human_guidance() {
    let offline = WhatsNew::offline(installed_version());
    assert!(offline.latest_version.is_none() && offline.active_fee_promotions.is_none());
    let online = report(
        "0.1.0",
        json!([release("v0.5.1", "Download a new installer")]),
    );
    assert_eq!(online.upgrade_command, offline.upgrade_command);
    assert_eq!(online.human_note, offline.human_note);
}

#[test]
fn markdown_wrapping_preserves_command_labels_and_offer_terms() {
    let body = include_str!("../tests/fixtures/announcement.md");
    let result = report("0.5.0", json!([release("v0.5.1", body)]));
    assert_eq!(
        result.releases[0].commands,
        [
            "kraken workspace list",
            "kraken workspace show",
            "kraken workspace reset"
        ]
    );
    let offers = result.active_fee_promotions.unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].name, "Kraken Pro fee holiday");
    assert_eq!(
        offers[0].source_url.as_str(),
        "https://www.kraken.com/legal/fee-holiday-terms"
    );
    assert_eq!(offers[0].ends_on.to_string(), "2026-12-31");

    let body = "### Fee promotions\n\n- [November maker\n  holiday](https://example.com/terms) \
                (2026-11-01 to 2026-12-31)";
    let result = report("0.5.0", json!([release("v0.5.1", body)]));
    assert_eq!(
        result.active_fee_promotions.unwrap()[0].name,
        "November maker holiday"
    );
}
