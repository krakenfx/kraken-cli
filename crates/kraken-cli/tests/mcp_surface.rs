//! Pins for this binary's MCP surface: what the real tool surface produces, and
//! the danger-policy rules that a snapshot cannot enforce.
//!
//! Two layers, deliberately different in kind:
//! - **Snapshots** freeze the produced surface — every tool's group, gate, and
//!   acknowledgment shape. A diff is a deliberate contract change, reviewed via
//!   `cargo insta review`; a `DANGEROUS` marker disappearing is a money-safety
//!   change and must be reviewed as one.
//! - **Rules** guard what a snapshot cannot: forcing functions over commands
//!   that do not exist yet, and the cross-check against the workspace guard's
//!   own refusal set.
//!
//! What is *no longer* here: the four tests that held a hand-written catalog in
//! step with the clap tree. There is one surface now, derived from the command
//! tree's types, and `kraken_contract::tool`'s own tests pin it against clap.

#![allow(clippy::unwrap_used, clippy::panic)]

use kraken_contract::tool::{Effect, Service, Surface};
use kraken_mcp::{GateMode, ToolEntry, ToolRegistry};
use serde_json::Value;
use std::collections::BTreeSet;

/// A path relative to the repository root.
///
/// These tests assert on repository documents — the published catalog and the
/// agent-facing guides — not on crate assets, so they read the files that
/// actually ship rather than a copy vendored per crate.
macro_rules! repo_file {
    ($path:literal) => {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path)
    };
}

fn catalog() -> Value {
    serde_json::from_str(include_str!(repo_file!("agents/tool-catalog.json"))).unwrap()
}

/// The full service set a `--services all` server exposes, resolved the same
/// way the server resolves it.
fn all_services() -> Vec<Service> {
    kraken_mcp::parse_services("all").unwrap()
}

fn full_registry(mode: GateMode) -> ToolRegistry {
    ToolRegistry::build(Surface::shared(), &all_services(), false, mode).unwrap()
}

/// One snapshot line per tool: name, service group, and its gate posture.
/// Asserts on the way that discovery and the gate tell one story — the danger
/// prefix and the required acknowledgment appear together exactly on armed
/// tools, and the destructive annotation on those plus any with a live shape.
fn surface_line(tool: &ToolEntry, mode: GateMode) -> String {
    let armed = tool.armed_under(mode);
    let schema = tool.input_schema();
    let ack_required = schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|names| names.iter().any(|name| name == "acknowledged"));
    let ack_optional = !ack_required
        && schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|properties| properties.contains_key("acknowledged"));

    assert_eq!(
        armed,
        tool.description().starts_with("[DANGEROUS"),
        "{}: danger prefix out of step with the gate",
        tool.name()
    );
    assert_eq!(
        armed || tool.effect() == Effect::LocalOrLive,
        tool.destructive_hint(),
        "{}: destructive annotation out of step with the gate",
        tool.name()
    );
    assert_eq!(
        armed,
        ack_required,
        "{}: required acknowledgment out of step with the gate",
        tool.name()
    );

    let marker = match (armed, ack_optional) {
        (true, _) => "DANGEROUS ack-required",
        (false, true) => "ack-optional",
        (false, false) => "-",
    };
    format!("{:<40} {:<12} {marker}", tool.name(), tool.group())
}

// --- Surface snapshots ------------------------------------------------------

/// The complete guarded tool surface against the real account: every tool a
/// `--services all` server advertises, with its group and gate posture.
#[test]
fn guarded_tool_surface_is_pinned() {
    let registry = full_registry(GateMode::Master);
    for tool in registry.tools() {
        assert!(
            tool.group() != Service::Websocket,
            "{}: streaming groups are excluded from MCP v1",
            tool.name()
        );
    }
    let mut lines: Vec<String> = registry
        .tools()
        .map(|t| surface_line(t, GateMode::Master))
        .collect();
    lines.sort();
    insta::assert_snapshot!(lines.join("\n"));
}

/// Exactly the mode-routed trading verbs relax inside a paper workspace — the
/// contract's `PaperSafe` set as the gate actually applies it. Anything
/// appearing here executes UNPROMPTED in a paper workspace; anything leaving
/// here re-arms against the real account.
#[test]
fn paper_gate_relaxes_exactly_the_mode_routed_verbs() {
    let registry = full_registry(GateMode::Master);
    let mut relaxed: Vec<String> = registry
        .tools()
        .filter(|t| t.armed_under(GateMode::Master) && !t.armed_under(GateMode::Paper))
        .map(|t| t.name().to_string())
        .collect();
    relaxed.sort();
    let armed_paper: BTreeSet<&str> = registry
        .tools()
        .filter(|t| t.armed_under(GateMode::Paper))
        .map(ToolEntry::name)
        .collect();
    let armed_master: BTreeSet<&str> = registry
        .tools()
        .filter(|t| t.armed_under(GateMode::Master))
        .map(ToolEntry::name)
        .collect();
    assert!(
        armed_paper.is_subset(&armed_master),
        "the paper gate must never arm a tool the master gate leaves ungated"
    );
    insta::assert_snapshot!(relaxed.join("\n"));
}

// --- Danger-policy rules ----------------------------------------------------

/// Forcing function the surface snapshot cannot be: the snapshot only pins
/// commands as they are classified today, and a snapshot diff can be
/// rubber-stamped. Here every tool whose words match a mutating verb, or that
/// takes a mutating argument, must be dangerous or consciously exempted —
/// including commands that do not exist yet. Do not weaken MUTATING_VERBS to
/// make this pass; investigate every hit. `set`/`create`/`delete` are in the
/// list because a settings mutation is destructive with no money verb anywhere
/// in its name.
#[test]
fn mutating_commands_are_classified_dangerous() {
    const MUTATING_VERBS: &[&str] = &[
        "order",
        "buy",
        "sell",
        "cancel",
        "withdraw",
        "transfer",
        "allocate",
        "deallocate",
        "amend",
        "edit",
        "batch",
        "reset",
        "stake",
        "unstake",
        "set",
        "create",
        "delete",
        "export",
    ];
    // `deposit addresses --new` takes an address from the account's pool.
    const MUTATING_ARGUMENTS: &[&str] = &["new"];
    // Adding an entry here is the explicit "reviewed, mutates nothing on the
    // real account" decision. Each one needs a justification.
    const SAFE_EXCEPTIONS: &[&str] = &[
        // Read-only status queries on prior allocations/orders/exports.
        "earn allocate-status",
        "earn deallocate-status",
        "export-status",
        "futures order-status",
        // Local manifest. `--mode live` is armed per call by the LocalOrLive
        // effect; real-account routing is gated at `workspace promote`.
        "workspace create",
        // Local session cursor, unauthenticated.
        "session state set",
        // Local artifact derivation from an already-recorded session; running
        // one goes through the normal session/order gates.
        "recipe create",
    ];

    let surface = Surface::shared();
    for tool in surface.iter() {
        let command = tool.path().to_string();
        let words: Vec<&str> = command.split([' ', '-']).collect();
        // Paper engines simulate against live prices; no real money moves.
        if words.contains(&"paper") {
            continue;
        }
        let mutating_verb = words.iter().any(|w| MUTATING_VERBS.contains(w));
        let mutating_argument = tool.arguments().any(|a| MUTATING_ARGUMENTS.contains(&a));
        if !mutating_verb && !mutating_argument {
            continue;
        }
        if SAFE_EXCEPTIONS.contains(&command.as_str()) {
            continue;
        }
        assert!(
            tool.effect.is_dangerous(),
            "`{command}` matches a mutating verb or argument but is classified {:?}; either \
             declare it Dangerous in its `tools!` line (a reviewed surface-snapshot change) or \
             add it to SAFE_EXCEPTIONS with a justification",
            tool.effect
        );
    }
}

// --- Docs surface pins ------------------------------------------------------

/// The catalog is generated, not written: it is exactly what `--emit-catalog`
/// produces from the command tree. A failure here means the tree changed and
/// the checked-in file was not regenerated — not that the file is wrong to
/// differ.
///
/// Compared as JSON values, so formatting is not part of the contract.
#[test]
fn the_published_catalog_is_the_generated_one() {
    let generated = serde_json::to_value(kraken_mcp::Catalog::generate(
        env!("CARGO_PKG_VERSION").to_owned(),
    ))
    .unwrap();
    assert_eq!(
        generated,
        catalog(),
        "agents/tool-catalog.json is stale; regenerate it with `just catalog`"
    );
}

/// The docs agents read, for the count and star-ask checks. The README keeps a
/// star ask for people, so the count check adds it and its diagrams on its own.
const AGENT_DOCS: &[(&str, &str)] = &[
    ("CLAUDE.md", include_str!(repo_file!("CLAUDE.md"))),
    ("CONTEXT.md", include_str!(repo_file!("CONTEXT.md"))),
    ("AGENTS.md", include_str!(repo_file!("AGENTS.md"))),
    (
        "skills/kraken-mcp-integration/SKILL.md",
        include_str!(repo_file!("skills/kraken-mcp-integration/SKILL.md")),
    ),
    (
        "agents/README.md",
        include_str!(repo_file!("agents/README.md")),
    ),
    // Agents read the LLM index and the Codex plugin manifest; both claim a
    // command count.
    ("llms.txt", include_str!(repo_file!("llms.txt"))),
    (
        ".codex-plugin/plugin.json",
        include_str!(repo_file!(".codex-plugin/plugin.json")),
    ),
    (
        "skills/README.md",
        include_str!(repo_file!("skills/README.md")),
    ),
    (
        "skills/INDEX.md",
        include_str!(repo_file!("skills/INDEX.md")),
    ),
    // llms.txt sends agents to every guide.
    (
        "guides/ai-agents.md",
        include_str!(repo_file!("guides/ai-agents.md")),
    ),
    (
        "guides/authentication.md",
        include_str!(repo_file!("guides/authentication.md")),
    ),
    (
        "guides/commands.md",
        include_str!(repo_file!("guides/commands.md")),
    ),
    (
        "guides/installation.md",
        include_str!(repo_file!("guides/installation.md")),
    ),
    ("guides/mcp.md", include_str!(repo_file!("guides/mcp.md"))),
    (
        "guides/paper-trading.md",
        include_str!(repo_file!("guides/paper-trading.md")),
    ),
    (
        "guides/quick-start.md",
        include_str!(repo_file!("guides/quick-start.md")),
    ),
    (
        "guides/troubleshooting.md",
        include_str!(repo_file!("guides/troubleshooting.md")),
    ),
    (
        "guides/workspaces.md",
        include_str!(repo_file!("guides/workspaces.md")),
    ),
];

/// Published manifests, the field that carries the workspace version, and
/// their text.
const MANIFESTS: &[(&str, &str, &str)] = &[
    (
        ".claude-plugin/plugin.json",
        "version",
        include_str!(repo_file!(".claude-plugin/plugin.json")),
    ),
    (
        ".codex-plugin/plugin.json",
        "version",
        include_str!(repo_file!(".codex-plugin/plugin.json")),
    ),
    (
        ".cursor-plugin/plugin.json",
        "version",
        include_str!(repo_file!(".cursor-plugin/plugin.json")),
    ),
    (
        "gemini-extension.json",
        "version",
        include_str!(repo_file!("gemini-extension.json")),
    ),
    (
        "agents/error-catalog.json",
        "cli_version",
        include_str!(repo_file!("agents/error-catalog.json")),
    ),
];

/// Pin the numeric surface claims in the agent-facing docs to the catalogs,
/// so adding a command (or error category) can't silently strand the
/// "N commands" prose again. Any number written before "commands" must be
/// the catalog total or its dangerous count; "N groups" must match the
/// catalog's group map; "N error categories" must match the error catalog.
#[test]
fn doc_surface_count_claims_match_the_catalogs() {
    /// Numbers written immediately before `unit`, e.g. "173 commands".
    fn count_claims(text: &str, unit: &str) -> Vec<usize> {
        text.match_indices(unit)
            .filter_map(|(idx, _)| {
                let digits: String = text[..idx]
                    .chars()
                    .rev()
                    .take_while(char::is_ascii_digit)
                    .collect();
                digits.chars().rev().collect::<String>().parse().ok()
            })
            .collect()
    }

    let catalog = catalog();
    let commands = catalog["commands"].as_array().unwrap();
    let total = commands.len();
    let dangerous = commands
        .iter()
        .filter(|c| c["dangerous"].as_bool() == Some(true))
        .count();
    let groups = catalog["groups"].as_object().unwrap().len();
    let errors: Value =
        serde_json::from_str(include_str!(repo_file!("agents/error-catalog.json"))).unwrap();
    let categories = errors["categories"].as_array().unwrap().len();
    let tools = commands.iter().filter(|c| c["reach"] == "tool").count();
    // Older sections keep their own release's numbers.
    let unreleased = unreleased_changelog();
    let skills = skill_files().len();
    // A page added to guides/ states counts too, so it has to be in AGENT_DOCS.
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../guides")).unwrap() {
        let file = entry.unwrap().file_name();
        let file = file.to_string_lossy();
        // An editor lock or a macOS `._` twin beside a page is not a page.
        if file.ends_with(".md") && !file.starts_with('.') {
            let page = format!("guides/{file}");
            assert!(
                AGENT_DOCS.iter().any(|(name, _)| *name == page),
                "{page} is not in AGENT_DOCS, so nothing pins the counts it states"
            );
        }
    }

    let mut command_claims = 0;
    let mut tool_claims = 0;
    // The README's architecture diagram states the counts as SVG text.
    let readme = [
        ("README.md", include_str!(repo_file!("README.md"))),
        (
            "assets/architecture-dark.svg",
            include_str!(repo_file!("assets/architecture-dark.svg")),
        ),
        (
            "assets/architecture-light.svg",
            include_str!(repo_file!("assets/architecture-light.svg")),
        ),
    ];
    for (name, text) in readme
        .into_iter()
        .chain(AGENT_DOCS.iter().copied())
        .chain([("CHANGELOG.md [Unreleased]", unreleased)])
    {
        // Markdown re-wraps prose, which can split a number from its unit.
        let text = &text.split_whitespace().collect::<Vec<_>>().join(" ");
        for n in count_claims(text, " commands") {
            command_claims += 1;
            assert!(
                n == total || n == dangerous,
                "{name} claims {n} commands; the catalog has {total} (dangerous: {dangerous})"
            );
        }
        for n in count_claims(text, " groups") {
            assert_eq!(
                n, groups,
                "{name} claims {n} groups; the catalog has {groups}"
            );
        }
        for n in count_claims(text, " error categories") {
            assert_eq!(
                n, categories,
                "{name} claims {n} error categories; the error catalog has {categories}"
            );
        }
        // What an MCP client can call: "180 request/response commands" drifted
        // because the number does not sit right before "commands".
        for unit in [
            " request/response commands",
            " MCP tools",
            " of them are callable as MCP tools",
            " of the CLI's commands as MCP tools",
        ] {
            for n in count_claims(text, unit) {
                tool_claims += 1;
                assert_eq!(
                    n, tools,
                    "{name} claims {n}{unit}; the catalog has {tools} tools"
                );
            }
        }
        for unit in [" agent skills", " goal-oriented"] {
            for n in count_claims(text, unit) {
                assert_eq!(
                    n, skills,
                    "{name} claims {n}{unit}; the repo has {skills} skills"
                );
            }
        }
        let claims = every_command_as_a_tool(text);
        assert!(
            claims.is_empty(),
            "{name} says every command is an MCP tool ({claims:?}); kraken-mcp serves {tools} of \
             the {total}"
        );
    }
    assert!(
        tool_claims >= 1,
        "no MCP tool-count claim found — if the docs dropped it, retire this pin consciously"
    );
    assert!(
        command_claims >= 5,
        "only {command_claims} command-count claims found — if the docs dropped their numbers, \
         retire this pin consciously"
    );
}

/// Phrases such as "exposes all CLI commands as tools": false at any total,
/// because streams and interactive commands are not MCP tools.
fn every_command_as_a_tool(text: &str) -> Vec<String> {
    fn bare(word: &str) -> String {
        word.trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_lowercase()
    }
    fn ends_clause(word: &str) -> bool {
        word.ends_with([',', '.', ';', ':'])
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut claims = Vec::new();
    for (at, noun) in words.iter().enumerate() {
        if !matches!(bare(noun).as_str(), "command" | "commands") || ends_clause(noun) {
            continue;
        }
        let Some(opener) = (at.saturating_sub(5)..at)
            .rev()
            .take_while(|&i| !ends_clause(words[i]))
            .find(|&i| matches!(bare(words[i]).as_str(), "all" | "every"))
        else {
            continue;
        };
        if opener > 0 && bare(words[opener - 1]) == "not" {
            continue;
        }
        // Within one clause:
        // "commands [are|is] [callable] as [a|an] [structured] [MCP] tools".
        let mut tail = Vec::new();
        for word in &words[at + 1..words.len().min(at + 8)] {
            tail.push(bare(word));
            if ends_clause(word) {
                break;
            }
        }
        let mut next = 0;
        if matches!(tail.first().map(String::as_str), Some("are" | "is")) {
            next += 1;
        }
        if tail.get(next).is_some_and(|w| w != "as") {
            next += 1;
        }
        if tail.get(next).is_none_or(|w| w != "as") {
            continue;
        }
        next += 1;
        if matches!(tail.get(next).map(String::as_str), Some("a" | "an")) {
            next += 1;
        }
        if tail
            .get(next)
            .is_some_and(|w| w != "mcp" && !w.starts_with("tool"))
        {
            next += 1;
        }
        if tail.get(next).is_some_and(|w| w == "mcp") {
            next += 1;
        }
        if tail.get(next).is_some_and(|w| w.starts_with("tool")) {
            claims.push(words[opener..=at + 1 + next].join(" "));
        }
    }
    claims
}

#[test]
fn every_command_as_a_tool_is_recognised() {
    for claim in [
        "Built-in MCP server that exposes all CLI commands as tools for LLM agents.",
        "kraken-mcp serves all 188 commands as MCP tools.",
        "All 188 commands are callable as MCP tools.",
        "It exposes every command as an MCP tool.",
        "Expose all Kraken CLI commands as tools for AI agents",
        "It exposes all 188 CLI commands as structured tools that any MCP client can call.",
    ] {
        assert_eq!(every_command_as_a_tool(claim).len(), 1, "{claim}");
    }
    for fine in [
        "The catalog lists all 188 commands; kraken-mcp serves 152 MCP tools.",
        "It serves 152 of the CLI's commands as MCP tools.",
        "Not all commands are callable as MCP tools.",
        "All 188 commands, each callable one with a generated argument schema.",
        "every command as a JSON object",
    ] {
        assert!(every_command_as_a_tool(fine).is_empty(), "{fine}");
    }
}

/// A live fee rate depends on the account's tier and the pair, so a shipped
/// skill states none: it reads one.
#[test]
fn no_skill_states_a_stale_fee_rate_or_a_deprecated_fee_command() {
    const STALE_RATES: [&str; 4] = ["0.26%", "0.16%", "0.0026", "0.0016"];
    const DEPRECATED: [&str; 2] = [
        "kraken futures feeschedules",
        "kraken futures fee-schedule-volumes",
    ];
    let mut found = Vec::new();
    for (path, text) in skill_files() {
        for (n, line) in text.lines().enumerate() {
            // A paper workspace's own default may be stated; a live rate may not.
            let stale_rate =
                STALE_RATES.iter().any(|rate| line.contains(rate)) && !line.contains("paper");
            let deprecated =
                DEPRECATED.iter().any(|cmd| line.contains(cmd)) && !line.contains("deprecated");
            if stale_rate || deprecated || line.contains("Starter tier") {
                found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "skills state a fee rate or a deprecated fee command: {found:#?}"
    );
}

/// Every shipped `skills/*/SKILL.md` and its text.
fn skill_files() -> Vec<(std::path::PathBuf, String)> {
    let skills = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let files: Vec<_> = std::fs::read_dir(&skills)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("SKILL.md"))
        .filter(|path| path.is_file())
        .map(|path| {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            (path, text)
        })
        .collect();
    assert!(
        !files.is_empty(),
        "no SKILL.md read under {}",
        skills.display()
    );
    files
}

/// `CHANGELOG.md` down to the end of `[Unreleased]`: the next release notes.
fn unreleased_changelog() -> &'static str {
    let changelog = include_str!(repo_file!("CHANGELOG.md"));
    let after_heading = changelog
        .find("## [Unreleased]")
        .map_or(0, |at| at + "## [Unreleased]".len());
    &changelog[..changelog[after_heading..]
        .find("\n## [")
        .map_or(changelog.len(), |end| after_heading + end)]
}

include!(repo_file!("crates/kraken-release/src/star_ask.rs"));

/// No skill, agent doc, plugin manifest, tool description or release note asks
/// for a star.
#[test]
fn no_agent_facing_file_asks_for_a_star() {
    let fixed = AGENT_DOCS
        .iter()
        .copied()
        .chain(MANIFESTS.iter().map(|&(name, _, text)| (name, text)))
        .chain([
            (
                ".claude-plugin/marketplace.json",
                include_str!(repo_file!(".claude-plugin/marketplace.json")),
            ),
            (
                "agents/tool-catalog.json",
                include_str!(repo_file!("agents/tool-catalog.json")),
            ),
            // `whats-new` returns the release notes to agents.
            ("CHANGELOG.md [Unreleased]", unreleased_changelog()),
        ])
        // Keyed by name: a manifest can also be an agent doc.
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .filter(|(_, text)| asks_for_a_star(text))
        .map(|(name, _)| name.to_owned());
    let skills = skill_files()
        .into_iter()
        .filter(|(_, text)| asks_for_a_star(text))
        .map(|(path, _)| path.display().to_string());
    let asks: Vec<_> = fixed.chain(skills).collect();
    assert!(
        asks.is_empty(),
        "agent-facing files ask for a star: {asks:#?}"
    );
}

/// The per-group tables in README.md, guides/commands.md and AGENTS.md must
/// match the catalog.
/// Their counts drifted (websocket, workspace, auth, utility) and AGENTS.md
/// lost a group, which no total-count claim could notice. A row counts when
/// its first cell is a catalog group and a later cell is a plain number;
/// the permission tables carry no number and are skipped.
#[test]
fn doc_group_tables_match_the_catalog() {
    let mut groups = std::collections::BTreeMap::<String, usize>::new();
    for command in catalog()["commands"].as_array().unwrap() {
        *groups
            .entry(command["group"].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    for (name, text) in [
        ("README.md", include_str!(repo_file!("README.md"))),
        (
            "guides/commands.md",
            include_str!(repo_file!("guides/commands.md")),
        ),
        ("AGENTS.md", include_str!(repo_file!("AGENTS.md"))),
    ] {
        let mut seen = BTreeSet::new();
        for line in text.lines().filter(|l| l.trim_start().starts_with('|')) {
            let cells: Vec<&str> = line
                .trim()
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect();
            let Some(&expected) = cells.first().and_then(|group| groups.get(*group)) else {
                continue;
            };
            let Some(count) = cells[1..].iter().find_map(|c| c.parse::<usize>().ok()) else {
                continue;
            };
            assert_eq!(
                count, expected,
                "{name}: group `{}` claims {count} commands; the catalog has {expected}",
                cells[0]
            );
            seen.insert(cells[0]);
        }
        let missing: Vec<&String> = groups
            .keys()
            .filter(|g| !seen.contains(g.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "{name}'s group table misses {missing:?}"
        );
    }
}

/// `/plugin install kraken-cli@kraken` resolves `kraken` as the marketplace and
/// `kraken-cli` as a plugin it lists from this repo; a rename on either side
/// breaks every new install while the build stays green.
#[test]
fn the_plugin_marketplace_lists_this_repos_plugin() {
    let marketplace: Value =
        serde_json::from_str(include_str!(repo_file!(".claude-plugin/marketplace.json"))).unwrap();
    let plugin: Value =
        serde_json::from_str(include_str!(repo_file!(".claude-plugin/plugin.json"))).unwrap();
    assert_eq!(marketplace["name"], "kraken");
    let entries = marketplace["plugins"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e["source"] == "./" && e["name"] == plugin["name"]),
        "no marketplace entry points at this repo's plugin `{}`",
        plugin["name"]
    );
}

/// Each plugin manifest and the hand-written error catalog publish a version,
/// and the release bump edits `Cargo.toml`: a file left behind ships the
/// previous number. The tool catalog's `cli_version` is generated, so
/// `the_published_catalog_is_the_generated_one` already holds it.
#[test]
fn published_manifests_carry_the_workspace_version() {
    for (name, field, text) in MANIFESTS {
        let manifest: Value =
            serde_json::from_str(text).unwrap_or_else(|e| panic!("{name} is valid JSON: {e}"));
        assert_eq!(
            manifest[*field],
            env!("CARGO_PKG_VERSION"),
            "{name}'s `{field}` is not the workspace version; bump it with Cargo.toml"
        );
    }
}

/// The `kraken` binary must link neither the MCP protocol library nor the
/// REPL's line editor.
///
/// That is what the [`ToolHost`](kraken_mcp::ToolHost) seam is for: only the
/// `kraken-mcp` binary carries rmcp, and only `kraken-shell` carries rustyline.
/// All three binaries ship from this package so one installer carries them, so
/// this manifest names both crates and a manifest walk cannot tell; the built
/// files can. A linked crate leaves its registry directory (`rmcp-3.5.1/src/…`)
/// in its panic locations. The siblings are the positive controls: a scan that
/// no longer finds the crate in them fails instead of passing blind.
#[test]
fn the_kraken_binary_links_neither_rmcp_nor_rustyline() {
    let read =
        |path: &str| std::fs::read(path).unwrap_or_else(|e| panic!("{path} is readable: {e}"));
    let kraken = read(env!("CARGO_BIN_EXE_kraken"));
    let mcp = read(env!("CARGO_BIN_EXE_kraken-mcp"));
    let shell = read(env!("CARGO_BIN_EXE_kraken-shell"));

    assert!(
        links(&mcp, "rmcp"),
        "no rmcp path in kraken-mcp: the scan has gone blind"
    );
    assert!(
        links(&shell, "rustyline"),
        "no rustyline path in kraken-shell: the scan has gone blind"
    );
    assert!(
        !links(&kraken, "rmcp"),
        "kraken links rmcp; the protocol belongs behind the ToolHost seam"
    );
    assert!(
        !links(&kraken, "rustyline"),
        "kraken links rustyline; the line editor belongs to kraken-shell"
    );
}

/// The engine never depends on a front-end, so no front-end library can reach
/// `kraken` through it. Walked from `kraken-app`'s manifest outward, workspace
/// crates only: no registry crate depends on ours.
#[test]
fn the_engine_ships_no_front_end_dependency() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate sits in the workspace's crates/ directory")
        .to_owned();

    let mut pending = vec!["kraken-app".to_owned()];
    let mut walked = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !walked.insert(name.clone()) {
            continue;
        }
        let manifest = crates.join(&name).join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest)
            .unwrap_or_else(|e| panic!("{name}'s manifest is readable: {e}"));
        let shipped = shipped_dependencies(&text);
        for front_end in [
            "rmcp",
            "rustyline",
            "kraken-mcp",
            "kraken-shell",
            "kraken-cli",
        ] {
            assert!(
                !shipped.contains(front_end),
                "{name} ships {front_end}; the engine never depends on a front-end"
            );
        }
        pending.extend(
            shipped
                .into_iter()
                .filter(|dep| crates.join(dep).is_dir())
                .map(str::to_owned),
        );
    }
    assert!(
        walked.len() > 1,
        "the walk followed nothing out of kraken-app — it has stopped reading manifests"
    );
}

/// The layer-0 crates are pure data: no runtime, no transport, and no clap in
/// the one that builds requests. Each manifest is read directly, since the
/// crates the walk above follows do depend on these.
#[test]
fn layer_zero_ships_no_io_dependency() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate sits in the workspace's crates/ directory")
        .to_owned();
    let io = [
        "tokio",
        "reqwest",
        "tokio-tungstenite",
        "kraken-rest",
        "kraken-ws",
    ];
    for (name, forbidden) in [
        ("kraken-core", &io[..]),
        ("kraken-types", &[&io[..], &["clap"]].concat()),
    ] {
        let manifest = crates.join(name).join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest)
            .unwrap_or_else(|e| panic!("{name}'s manifest is readable: {e}"));
        let shipped = shipped_dependencies(&text);
        assert!(
            shipped.contains("rust_decimal"),
            "{name} ships no rust_decimal — the manifest read has gone blind"
        );
        for dep in forbidden {
            assert!(
                !shipped.contains(dep),
                "{name} ships {dep}; layer 0 is pure data"
            );
        }
    }
}

/// The paper engines price through the one port a host implements, so
/// nothing they ship reaches a runtime, a venue client or the orchestrator.
/// The walk follows kraken-paper's own crates; clap is checked on its manifest
/// alone, since kraken-core offers it as an optional feature.
#[test]
fn the_paper_engines_ship_no_runtime_venue_or_orchestrator() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate sits in the workspace's crates/ directory")
        .to_owned();
    let read = |name: &str| {
        std::fs::read_to_string(crates.join(name).join("Cargo.toml"))
            .unwrap_or_else(|e| panic!("{name}'s manifest is readable: {e}"))
    };
    assert!(
        !shipped_dependencies(&read("kraken-paper")).contains("clap"),
        "kraken-paper ships clap; its requests are typed, not parsed"
    );

    let mut pending = vec!["kraken-paper".to_owned()];
    let mut walked = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !walked.insert(name.clone()) {
            continue;
        }
        let text = read(&name);
        let shipped = shipped_dependencies(&text);
        for forbidden in [
            "tokio",
            "reqwest",
            "tokio-tungstenite",
            "kraken-rest",
            "kraken-ws",
            "kraken-contract",
            "kraken-app",
        ] {
            assert!(
                !shipped.contains(forbidden),
                "{name} ships {forbidden}; the paper engines reach the market only through \
                 MarketFeed"
            );
        }
        pending.extend(
            shipped
                .into_iter()
                .filter(|dep| crates.join(dep).is_dir())
                .map(str::to_owned),
        );
    }
    assert!(
        walked.len() > 1,
        "the walk followed nothing out of kraken-paper — it has stopped reading manifests"
    );
}

/// The crates that own the product's logic. Each reaches an exchange only
/// through a port its host implements, so no transport is reachable from any of
/// them, directly or through a workspace crate.
const DOMAIN_CRATES: [&str; 9] = [
    "kraken-attribution",
    "kraken-paper",
    "kraken-workspace",
    "kraken-session",
    "kraken-recording",
    "kraken-replay",
    "kraken-lab",
    "kraken-recipe",
    "kraken-release",
];

/// Transport dependencies a domain crate must never ship. `tokio` is absent on
/// purpose: `kraken-replay` paces playback on its timer.
const TRANSPORT_DEPENDENCIES: [&str; 5] = [
    "kraken-rest",
    "kraken-ws",
    "reqwest",
    "tokio-tungstenite",
    "kraken-sdk",
];

fn workspace_crates_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| panic!("this crate sits in the workspace's crates/ directory"))
        .to_owned()
}

fn read_manifest(crates: &std::path::Path, name: &str) -> String {
    std::fs::read_to_string(crates.join(name).join("Cargo.toml"))
        .unwrap_or_else(|e| panic!("{name}'s manifest is readable: {e}"))
}

#[test]
fn domain_crates_ship_no_transport() {
    let crates = workspace_crates_dir();
    let mut pending: Vec<String> = DOMAIN_CRATES.iter().map(|&name| name.to_owned()).collect();
    let mut walked = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !walked.insert(name.clone()) {
            continue;
        }
        let text = read_manifest(&crates, &name);
        let shipped = shipped_dependencies(&text);
        for transport in TRANSPORT_DEPENDENCIES {
            assert!(
                !shipped.contains(transport),
                "{name} ships {transport}; a domain crate reaches the exchange through a port \
                 that kraken-app's venue adapters implement"
            );
        }
        pending.extend(
            shipped
                .into_iter()
                .filter(|dep| crates.join(dep).is_dir())
                .map(str::to_owned),
        );
    }
    assert!(
        walked.len() > DOMAIN_CRATES.len(),
        "the walk followed nothing out of the domain crates — it has stopped reading manifests"
    );
}

/// Every workspace crate's layer: a crate may ship only crates in a strictly
/// lower one, which keeps `kraken-paper` clear of session and workspace and
/// `kraken-session` clear of workspace. A new crate must be placed here.
const LAYERS: [(&str, u8); 20] = [
    ("kraken-core", 0),
    ("kraken-types", 1),
    ("kraken-fees", 1),
    ("kraken-release", 1),
    ("kraken-recording", 1),
    ("kraken-auth", 1),
    ("kraken-ws", 1),
    ("kraken-rest", 2),
    ("kraken-contract", 2),
    ("kraken-paper", 2),
    ("kraken-attribution", 3),
    ("kraken-session", 3),
    ("kraken-workspace", 4),
    ("kraken-recipe", 4),
    ("kraken-replay", 4),
    ("kraken-lab", 5),
    ("kraken-app", 6),
    ("kraken-mcp", 7),
    ("kraken-shell", 7),
    ("kraken-cli", 8),
];

/// The only crate allowed to name an exchange client.
const TRANSPORT_HOST: &str = "kraken-app";
const TRANSPORT_CRATES: [&str; 3] = ["kraken-rest", "kraken-ws", "kraken-auth"];

#[test]
fn crate_graph_is_layered() {
    let crates = workspace_crates_dir();
    let layer_of = |name: &str| LAYERS.iter().find(|(n, _)| *n == name).map(|&(_, l)| l);

    let on_disk: BTreeSet<String> = std::fs::read_dir(&crates)
        .expect("the crates/ directory is readable")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let placed: BTreeSet<String> = LAYERS.iter().map(|(n, _)| (*n).to_owned()).collect();
    assert_eq!(
        on_disk, placed,
        "LAYERS and crates/ disagree: place every new crate, drop every removed one"
    );

    let mut edges = 0;
    for (name, layer) in LAYERS {
        let text = read_manifest(&crates, name);
        for dep in shipped_dependencies(&text) {
            let Some(dep_layer) = layer_of(dep) else {
                continue;
            };
            edges += 1;
            assert!(
                dep_layer < layer,
                "{name} (layer {layer}) ships {dep} (layer {dep_layer}); a crate depends only on \
                 lower layers"
            );
            assert!(
                name == TRANSPORT_HOST || !TRANSPORT_CRATES.contains(&dep),
                "{name} ships {dep}; only {TRANSPORT_HOST} names a transport crate"
            );
        }
    }
    assert!(
        edges > LAYERS.len(),
        "the walk found almost no edges — it has stopped reading manifests"
    );
}

/// `kraken-app` files outside `src/venue/` that may name a backend crate.
/// Test code counts: the app drops a backend only when its tests do.
const RAW_REST_OUTSIDE_THE_VENUE: &[&str] = &[];

#[test]
fn nothing_outside_the_venue_reaches_rest_raw() {
    let src = workspace_crates_dir().join("kraken-app").join("src");
    let venue = src.join("venue");
    let mut raw = BTreeSet::new();
    let mut pending = vec![src.clone()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path != venue {
                    pending.push(path);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && reaches_rest_raw(&std::fs::read_to_string(&path).unwrap())
            {
                let relative = path.strip_prefix(&src).unwrap();
                raw.insert(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let allowed: BTreeSet<String> = RAW_REST_OUTSIDE_THE_VENUE
        .iter()
        .map(|&path| path.to_owned())
        .collect();
    let joined: Vec<_> = raw.difference(&allowed).collect();
    assert!(
        joined.is_empty(),
        "{joined:?} reach kraken-rest or kraken-ws outside src/venue/; go through the venue"
    );
    let left: Vec<_> = allowed.difference(&raw).collect();
    assert!(
        left.is_empty(),
        "{left:?} no longer reach REST raw; drop them from RAW_REST_OUTSIDE_THE_VENUE"
    );
}

/// Any line but a `//` comment. A string naming one of these would fail the
/// test loudly, never pass it quietly.
fn reaches_rest_raw(source: &str) -> bool {
    const RAW: [&str; 6] = [
        "kraken_rest",
        "kraken_ws",
        "rest_bridge::",
        ".signed_in()",
        ".optional_signed_in()",
        ".rest()",
    ];
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .any(|line| RAW.iter().any(|raw| line.contains(raw)))
}

/// Whether a binary carries code from `krate`: a path segment
/// `<krate>-<digit>` (its registry directory), which a crate named
/// `<krate>-macros` or a mention in prose does not match.
fn links(binary: &[u8], krate: &str) -> bool {
    let needle = format!("{krate}-");
    binary.windows(needle.len() + 2).any(|w| {
        matches!(w[0], b'/' | b'\\')
            && w[1..].starts_with(needle.as_bytes())
            && w[needle.len() + 1].is_ascii_digit()
    })
}

/// The dependency names one manifest ships: every `[dependencies]` table and
/// `[dependencies.<name>]` sub-table, target-specific ones included, and no
/// `dev-` or `build-` one. `optional = true` counts as shipped, since a
/// feature turns it on.
///
/// Hand-read because the walk needs one field of the manifest and a TOML parser
/// would be a dependency of its own for it.
fn shipped_dependencies(manifest: &str) -> BTreeSet<&str> {
    let mut shipped = BTreeSet::new();
    let mut inside = false;
    for line in manifest.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            inside = false;
            match section.rsplit_once("dependencies.") {
                Some((prefix, name)) if ships(prefix) => {
                    shipped.insert(name.trim_matches('"'));
                }
                Some(_) => {}
                None => inside = section.strip_suffix("dependencies").is_some_and(ships),
            }
            continue;
        }
        if !inside || line.starts_with('#') || line.is_empty() {
            continue;
        }
        // `reqwest.workspace = true` names `reqwest`.
        if let Some(name) = line
            .split_once('=')
            .and_then(|(key, _)| key.split('.').next())
        {
            shipped.insert(name.trim().trim_matches('"'));
        }
    }
    shipped
}

/// Whether the header text before `dependencies` (empty, or a
/// `target.<cfg>.` prefix) names a table the crate ships.
fn ships(prefix: &str) -> bool {
    !prefix.ends_with("dev-") && !prefix.ends_with("build-")
}

#[test]
fn a_dependency_sub_table_counts_as_shipped() {
    let manifest = r#"
[package]
name = "probe"

[dependencies]
serde = { workspace = true }
kraken-types = { workspace = true, optional = true }
reqwest.workspace = true

[dependencies.kraken-rest]
workspace = true

[target.'cfg(unix)'.dependencies.libc]
version = "0.2"

[target.'cfg(unix)'.dependencies]
nix = "0.29"

[dev-dependencies.insta]
version = "1"

[build-dependencies]
cc = "1"

[features]
default = []
"#;
    let shipped: Vec<_> = shipped_dependencies(manifest).into_iter().collect();
    assert_eq!(
        shipped,
        [
            "kraken-rest",
            "kraken-types",
            "libc",
            "nix",
            "reqwest",
            "serde"
        ]
    );
}
