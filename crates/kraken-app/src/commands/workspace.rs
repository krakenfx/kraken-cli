//! Account commands backed by the [`Workspaces`] application facade.

mod fees;

use super::{Execute, journal_mirror::WorkspaceRead, paper};
use crate::{
    cli::AppContext,
    errors::{KrakenError, Result},
    logging::REAL_MONEY_TARGET,
    output::{CommandOutput, OutputFormat},
    url_policy::AccountEndpoint,
};
use kraken_contract::workspace::{
    Balance, Create, List, Promote, Report, Reset, Show, Status, WorkspaceCommand,
};
use kraken_paper::spot::{
    CommandEntry, FeeRates, Journal, SpotPaper,
    account::{Origin, PaperAccount},
};
use kraken_workspace::{
    CreateSpec, Target, WorkspaceBalances, WorkspaceMode, WorkspaceName, Workspaces,
    ledger::WorkspaceLedger,
};
use rust_decimal::Decimal;

/// The account a command addresses: explicit arg > active workspace > the
/// real account.
fn target(ctx: &AppContext, name: Option<&str>) -> Result<Target> {
    Ok(Target::resolve(name.or(ctx.workspace.as_deref()))?)
}

/// The facade over the outer config dir. Workspace commands address accounts
/// by name; they don't run inside one.
fn workspaces(ctx: &AppContext) -> Result<Workspaces> {
    Ok(Workspaces::new(ctx.config_root()?))
}

/// The named workspace and a context acting on its account, not the one the
/// command runs in. The admitted ledger is reused when it is that workspace's,
/// so its contract is read once.
fn addressed(ctx: &AppContext, name: &WorkspaceName) -> Result<(WorkspaceLedger, AppContext)> {
    let admitted = ctx
        .scope()?
        .readable()
        .and_then(|ledger| ledger.workspace())
        .filter(|workspace| workspace.name() == name);
    let workspace = match admitted {
        Some(workspace) => workspace.clone(),
        None => WorkspaceLedger::open(ctx.config_root()?, name)?,
    };
    let acting =
        super::attribution::acting_on(ctx, workspace.mode()).unwrap_or_else(|| ctx.clone());
    Ok((workspace, acting))
}

/// The one ceremony a live workspace opt-in follows: the briefing BEFORE the
/// yes/no, and both name the same account.
fn confirm_live_workspace(
    ctx: &AppContext,
    name: &str,
    capital: Decimal,
    currency: &str,
    question: impl FnOnce(&AccountEndpoint) -> String,
) -> Result<()> {
    let account = ctx.venues.spot_account();
    explain_live_workspace(ctx, &account, name, capital, currency);
    ctx.confirm_destructive(&question(&account))
}

/// Briefs once where a user opts into real money, since "allocation" needs
/// explaining there: in prose when [`briefs_in_prose`], else as one warning.
/// Takes fields, not a manifest, so a caller can explain before anything
/// exists.
fn explain_live_workspace(
    ctx: &AppContext,
    account: &AccountEndpoint,
    name: &str,
    capital: Decimal,
    currency: &str,
) {
    if briefs_in_prose(ctx.format, ctx.prompts_a_person()) {
        eprint!(
            "{}",
            live_workspace_briefing(account, name, capital, currency)
        );
        return;
    }
    tracing::warn!(
        target: REAL_MONEY_TARGET,
        custom_host = account.custom_host().map(tracing::field::display),
        workspace = name,
        allocation = %capital,
        currency,
        "live workspace on {account}: the venue does not enforce its allocation, and anything \
         else using the API key can spend it"
    );
}

/// A person answering the prompt reads the whole briefing, whatever `-o`
/// says; otherwise `-o json` keeps stderr to JSON lines.
fn briefs_in_prose(format: OutputFormat, prompts_a_person: bool) -> bool {
    prompts_a_person || format == OutputFormat::Table
}

fn live_workspace_briefing(
    account: &AccountEndpoint,
    name: &str,
    capital: Decimal,
    currency: &str,
) -> String {
    const RULE: &str = "────────────────────────────────────────────────────────────────────────";
    format!(
        "\
{RULE}
 LIVE WORKSPACE '{name}' — REAL ORDERS
 on {account}
{RULE}
 The commands do not change. `order buy`, `open-orders`, `balance`,
 `workspace status` and `workspace report` work exactly as they did on
 paper — but they now place and report REAL orders.

 The allocation: {capital} {currency} is this workspace's slice of the account.
 This CLI checks it before every order and computes the workspace's P&L
 against it, the same way paper capital works.

 The venue does NOT enforce the allocation. Funds, permissions and positions
 stay shared with the whole account, so anything else using the same API
 key can spend this allocation. It is not a subaccount.

 Fills are the venue's own, reconciled by transaction ID — nothing here
 is simulated. Every command shows `backing`: the allocation set against
 your real balance. If it reads `over_allocated` — or `unverified`, when
 the real balance cannot be read — this workspace stops spending the
 allocation until the account covers it again.
 That never blocks closing a position the workspace holds: an exit may
 spend its ledger and what its open orders have filled. An order the
 venue did not answer counts all it could bring in, but a market sell
 adds nothing until its fill is reconciled, so an outage can stop you
 buying back what you sold at market.
{RULE}
"
    )
}

/// A composed run reuses the account's fee model; on first use the caller
/// must choose one before the session can trade.
pub(crate) fn require_paper_workspace(
    ctx: &AppContext,
    name: &kraken_workspace::WorkspaceName,
    capital: Decimal,
    currency: &str,
) -> Result<()> {
    let workspaces = workspaces(ctx)?;
    match workspaces.manifest(name) {
        Ok(manifest) if manifest.mode == WorkspaceMode::Paper => Ok(()),
        Ok(manifest) => Err(KrakenError::Validation(format!(
            "the '{name}' workspace exists in {} mode; this run trades simulated fills only — \
             remove or rename workspaces/{name} to run it",
            manifest.mode
        ))),
        Err(kraken_workspace::WorkspaceError::NotFound(_)) => {
            Err(KrakenError::Validation(format!(
                "create the paper workspace first: kraken paper init {name} --capital {capital} \
                 --currency {currency} --fee-rate <rate>. You can also set both --maker-fee-rate \
                 <rate> and --taker-fee-rate <rate>, or use --fee-rates-from <PAIR>"
            )))
        }
        Err(err) => Err(err.into()),
    }
}

/// The one balances table shape, shared with the session-scoped `paper
/// balance` read that survives until runs replace sessions.
pub(crate) fn balance_rows(
    balances: &std::collections::BTreeMap<String, kraken_workspace::AssetBalance>,
) -> (Vec<String>, Vec<Vec<String>>) {
    let headers = ["Asset", "Total", "Reserved", "Available"]
        .map(String::from)
        .to_vec();
    let rows = balances
        .iter()
        .map(|(asset, balance)| {
            vec![
                asset.clone(),
                balance.total.to_string(),
                balance.reserved.to_string(),
                balance.available.to_string(),
            ]
        })
        .collect();
    (headers, rows)
}

/// The workspace contract as a table, shared by `create` and `show` so the two
/// can never label the same contract differently.
///
/// `allocation` marks a live *named* workspace — not the `default` real
/// account. Its capital is a claim on money you already hold rather than
/// capital the CLI minted, and the simulator's fill model does not govern its
/// fills.
fn contract_rows(
    name: &str,
    mode: WorkspaceMode,
    capital: String,
    fees: Option<FeeRates>,
    slippage_rate: Option<Decimal>,
    allocation: bool,
) -> Vec<(String, String)> {
    let mut rows = vec![
        ("Workspace".to_string(), name.to_string()),
        ("Mode".to_string(), mode.to_string()),
        (
            if allocation { "Allocation" } else { "Capital" }.to_string(),
            capital,
        ),
    ];
    if allocation {
        rows.push((
            "Fees".to_string(),
            crate::output::LIVE_FEES_NOTE.to_string(),
        ));
        return rows;
    }
    let dash = || "—".to_string();
    rows.push((
        "Maker fee rate".to_string(),
        fees.map_or_else(dash, |fees| fees.maker().to_string()),
    ));
    rows.push((
        "Taker fee rate".to_string(),
        fees.map_or_else(dash, |fees| fees.taker().to_string()),
    ));
    rows.push((
        "Slippage rate".to_string(),
        slippage_rate.map_or_else(dash, |rate| rate.to_string()),
    ));
    rows
}

/// Refuse a live allocation the account cannot cover.
///
/// The one moment a user is paying attention to the allocation is when they
/// type it, so an unbacked claim is refused here rather than disclosed forever
/// afterwards. That makes live creation need working credentials: a claim
/// nobody can check is not a safer claim.
async fn ensure_allocation_available(
    ctx: &AppContext,
    name: &kraken_workspace::WorkspaceName,
    capital: Decimal,
    currency: &str,
) -> Result<kraken_workspace::backing::Backing> {
    // `workspace create` measures the claim before the manifest canonicalises
    // it, so `--currency XBT` must already read as BTC here.
    let asset = kraken_types::AssetCode::from_wire(currency);
    let backing =
        super::journal_mirror::measure_backing(ctx, ctx.config_root()?, name, capital, asset)
            .await?;
    backing.ensure_claimable(currency)?;
    Ok(backing)
}

impl Execute for Create {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let name: WorkspaceName = self.name.parse()?;
        let capital = Decimal::from(self.capital);
        let mode = super::domain_bridge::workspace_mode(self.mode);
        let slippage_rate = self
            .slippage_rate
            .map_or(kraken_paper::spot::DEFAULT_SLIPPAGE_RATE.get(), Into::into);
        let currency = self.currency.to_uppercase();
        let workspaces = workspaces(ctx)?;
        workspaces.check_create(
            &name,
            mode,
            capital,
            slippage_rate,
            self.allow_pairs.as_deref(),
        )?;
        let acting = super::attribution::acting_on(ctx, mode);
        let (fees, source) = fees::Request::new(self.fees, mode)?
            .resolve(acting.as_ref().unwrap_or(ctx))
            .await?;
        // Measured before the workspace exists, and carried through so the
        // stamp below does not re-read the same venue balance.
        let backing = match mode {
            WorkspaceMode::Live => {
                Some(ensure_allocation_available(ctx, &name, capital, &currency).await?)
            }
            WorkspaceMode::Paper => None,
        };
        // The same ceremony `promote` requires, in the same order: the full
        // explanation BEFORE the yes/no, because direct live creation is the
        // shortcut past the evidence gate and must not also skip the moment
        // where the user learns what an allocation is.
        if let Some(backing) = &backing {
            confirm_live_workspace(ctx, name.as_ref(), capital, &currency, |account| {
                format!(
                    "Create LIVE workspace '{name}' on {account}? Its {capital} {currency} \
                     allocation is that account's money ({}).",
                    backing.summary()
                )
            })?;
        }
        // Re-measured AFTER the prompt: the figure the user confirmed goes
        // stale while they read it — a concurrent live create or an external
        // spend could claim the same balance in the meantime. The stamp below
        // carries this fresh reading.
        let backing = match backing {
            Some(_) => Some(ensure_allocation_available(ctx, &name, capital, &currency).await?),
            None => None,
        };
        let manifest = workspaces.create(
            CreateSpec {
                name,
                capital,
                currency,
                mode,
                fees: fees.for_new_account(mode)?,
                slippage_rate,
                allowed_pairs: self.allow_pairs,
            },
            ctx.origin(),
        )?;
        let rows = contract_rows(
            &manifest.name,
            manifest.mode,
            format!("{} {}", manifest.capital, manifest.currency),
            Some(manifest.fees),
            Some(manifest.slippage_rate),
            // `create` never makes the `default` account, so live means
            // allocation here.
            manifest.mode == WorkspaceMode::Live,
        );
        let mut out = CommandOutput::key_value(rows, serde_json::to_value(&manifest)?);
        if let Some(source) = source {
            source.stamp(&mut out)?;
        }
        if let Some(backing) = backing {
            let workspace = WorkspaceLedger::new(ctx.config_root()?, manifest)?;
            let sync =
                super::journal_mirror::LiveSync::with_measured_backing(ctx, &workspace, backing)
                    .await?;
            sync.stamp(&mut out);
        }
        Ok(out)
    }
}

/// What a listed row's money actually is. Without this column `default` and a
/// live workspace both render `Mode: live`, which hides the only distinction
/// that matters: one addresses the whole account, the other a slice of it.
fn scope_label(row: &kraken_workspace::ListedWorkspace) -> &'static str {
    if row.damaged.is_some() {
        return "unreadable";
    }
    if row.name == kraken_workspace::DEFAULT_WORKSPACE {
        return "whole real account";
    }
    match row.mode {
        WorkspaceMode::Paper => "simulated capital",
        WorkspaceMode::Live => "allocation of the real account",
    }
}

impl Execute for List {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let rows = workspaces(ctx)?.list()?;
        let table: Vec<Vec<String>> = rows
            .iter()
            .map(|row| {
                vec![
                    row.name.clone(),
                    row.mode.to_string(),
                    match (&row.capital, &row.currency) {
                        (Some(capital), Some(currency)) => format!("{capital} {currency}"),
                        _ => "—".to_string(),
                    },
                    scope_label(row).to_string(),
                    row.created_at
                        .map_or_else(|| "—".to_string(), |at| at.to_rfc3339()),
                    row.damaged.clone().unwrap_or_default(),
                ]
            })
            .collect();
        let data = serde_json::json!({
            "group": "workspace",
            "type": "list",
            "workspaces": rows,
        });
        let headers = ["Workspace", "Mode", "Capital", "Scope", "Created", "Note"]
            .map(String::from)
            .to_vec();
        Ok(CommandOutput::records(data, headers, table))
    }
}

impl Execute for Show {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let (overview, workspace) = match target(ctx, self.name.as_deref())? {
            Target::Default => (workspaces(ctx)?.show(&Target::Default)?, None),
            Target::Named(name) => {
                let (workspace, acting) = addressed(ctx, &name)?;
                let overview = workspace.manifest().clone().into();
                (overview, Some((workspace, acting)))
            }
        };
        let is_live_workspace = workspace
            .as_ref()
            .is_some_and(|(workspace, _)| workspace.mode() == WorkspaceMode::Live);
        let mut rows = contract_rows(
            &overview.name,
            overview.mode,
            match (&overview.capital, &overview.currency) {
                (Some(capital), Some(currency)) => format!("{capital} {currency}"),
                _ => "managed by the venue".to_string(),
            },
            overview.fees,
            overview.slippage_rate,
            is_live_workspace,
        );
        rows.push((
            "Created".to_string(),
            overview
                .created_at
                .map_or_else(|| "—".to_string(), |at| at.to_rfc3339()),
        ));
        let mut out = CommandOutput::key_value(rows, serde_json::to_value(&overview)?);
        if let Some((workspace, acting)) = workspace {
            WorkspaceRead::prepare(&acting, &workspace)
                .await?
                .stamp(&mut out);
        }
        Ok(out)
    }
}

impl Execute for Status {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match target(ctx, self.name.as_deref())? {
            // The real account: venue-held equity, exactly what `kraken
            // trade-balance` reports (auth required) — led by the mode, so
            // the reader always knows which account answered.
            Target::Default => {
                let mut out = CommandOutput::field_table(
                    &ctx.venues.spot().account().default_trade_balance().await?,
                )?;
                if let Some(object) = out.data.as_object_mut() {
                    object.insert("mode".to_string(), serde_json::json!("live"));
                }
                out.stamp_context_row("Mode", "live — the real Kraken account");
                Ok(out)
            }
            Target::Named(name) => {
                let (workspace, acting) = addressed(ctx, &name)?;
                let ctx = &acting;
                let read = WorkspaceRead::prepare(ctx, &workspace).await?;
                let journal = Journal::new(workspace.journal(), ctx.origin());
                let entry = CommandEntry {
                    name: "workspace status".to_string(),
                    ..CommandEntry::default()
                };
                // No session: the workspace's ambient account is the subject,
                // marked off the live venue either way.
                let paper = SpotPaper::new(journal, paper::PaperQuotes::live(ctx));
                let mut out = paper::execute_status(entry, paper, read.fill_source()).await?;
                read.stamp_workspace(&mut out, &workspace);
                Ok(out)
            }
        }
    }
}

impl Execute for Balance {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match target(ctx, self.name.as_deref())? {
            // The real account's balances live at the venue (auth required).
            // Straight to the venue view: `default` IS the master account, so
            // re-entering the mode router would only recurse.
            Target::Default => {
                let balances = ctx.venues.spot().account().balances().await?;
                let balances = if self.hide_zero {
                    balances.without_zero()
                } else {
                    balances
                };
                CommandOutput::own_table(&balances)
            }
            Target::Named(name) => {
                let (workspace, acting) = addressed(ctx, &name)?;
                let ctx = &acting;
                let read = WorkspaceRead::prepare(ctx, &workspace).await?;
                let balances = WorkspaceBalances {
                    workspace: workspace.manifest().name.clone(),
                    mode: workspace.mode(),
                    balances: kraken_workspace::journal_balances(
                        workspace.journal(),
                        ctx.origin(),
                    )?,
                };
                let balances = if self.hide_zero {
                    balances.without_zero()
                } else {
                    balances
                };
                let (headers, rows) = balance_rows(&balances.balances);
                let mut out =
                    CommandOutput::records(serde_json::to_value(&balances)?, headers, rows);
                read.stamp(&mut out);
                Ok(out)
            }
        }
    }
}

impl Execute for Reset {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Target::Named(name) = target(ctx, self.name.as_deref())? else {
            return Err(kraken_workspace::WorkspaceError::CapitalManaged(
                "'default' is the real Kraken account; there is no capital to reset to. Name a \
                 paper workspace: kraken workspace reset <name>."
                    .to_string(),
            )
            .into());
        };
        let (current, acting) = addressed(ctx, &name)?;
        if current.mode() == WorkspaceMode::Live {
            return Err(kraken_workspace::WorkspaceError::CapitalManaged(format!(
                "workspace '{name}' is live: its allocation cannot be reset, because the journal \
                 records real venue fills. Reset a paper workspace instead."
            ))
            .into());
        }
        let workspaces = workspaces(ctx)?;
        let capital = self.capital.map(Into::into);
        let slippage_rate = self.slippage_rate.map(Into::into);
        let fee_request = fees::Request::new(self.fees, current.mode())?;
        workspaces.check_reset(&name, capital, slippage_rate)?;
        if matches!(fee_request, fees::Request::Account(_)) {
            acting
                .venues
                .ensure_signed_in(kraken_contract::tool::Credentials::Spot)?;
        }
        ctx.confirm_destructive(&format!(
            "Reset workspace '{name}' to its starting capital? History survives in the journal."
        ))?;
        let (fees, source) = fee_request.resolve(&acting).await?;
        let manifest = workspaces.reset(
            &name,
            ctx.origin(),
            kraken_workspace::ResetOverrides {
                capital,
                currency: self.currency,
                fees,
                slippage_rate,
            },
        )?;
        let mut out = CommandOutput::key_value(
            vec![
                ("Workspace".to_string(), manifest.name.clone()),
                (
                    "Reset to".to_string(),
                    format!("{} {}", manifest.capital, manifest.currency),
                ),
            ],
            serde_json::json!({
                "group": "workspace",
                "type": "reset",
                "workspace": manifest.name,
                "capital": manifest.capital.to_string(),
                "currency": manifest.currency,
            }),
        );
        if let Some(source) = source {
            for (field, label, rate) in [
                ("maker_fee_rate", "Maker fee rate", manifest.fees.maker()),
                ("taker_fee_rate", "Taker fee rate", manifest.fees.taker()),
            ] {
                out.rows.push(vec![label.into(), rate.to_string()]);
                out.data[field] = serde_json::to_value(rate)?;
            }
            source.stamp(&mut out)?;
        }
        Ok(out)
    }
}

impl Execute for Promote {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Target::Named(name) = target(ctx, self.name.as_deref())? else {
            return Err(KrakenError::Validation(
                "'default' is the real Kraken account; there is nothing to promote. Name a paper \
                 workspace: kraken workspace promote <name>."
                    .to_string(),
            ));
        };
        let (workspace, acting) = addressed(ctx, &name)?;
        let ctx = &acting;
        let manifest = workspace.manifest();
        if manifest.mode == WorkspaceMode::Live {
            super::workspace_guard::warn_live_workspace(&workspace, &ctx.venues.spot_account());
            return Ok(CommandOutput::key_value(
                vec![
                    ("Workspace".to_string(), manifest.name.clone()),
                    ("Mode".to_string(), manifest.mode.to_string()),
                    ("Status".to_string(), "already live".to_string()),
                ],
                serde_json::json!({
                    "workspace": manifest.name,
                    "mode": "live",
                    "promoted": false,
                    "already_live": true,
                }),
            ));
        }
        let evidence = gather_promotion_evidence(&workspace, ctx.origin())?;
        let checklist = kraken_workspace::promote::evaluate(manifest, evidence.clone());
        if !checklist.promotable {
            if ctx.format == crate::output::OutputFormat::Table {
                render_checklist(&checklist);
            }
            return Err(kraken_workspace::WorkspaceError::NotPromotable {
                workspace: manifest.name.clone(),
                checklist: Box::new(checklist),
            }
            .into());
        }
        if ctx.format == crate::output::OutputFormat::Table {
            render_checklist(&checklist);
        }
        // The evidence gate says the strategy earned live money; this says the
        // account actually holds what the workspace will claim.
        let backing =
            ensure_allocation_available(ctx, &name, manifest.capital, &manifest.currency).await?;
        // The full explanation BEFORE the yes/no, the same ceremony as live
        // creation: a briefing delivered after the switch is not consent.
        confirm_live_workspace(
            ctx,
            &manifest.name,
            manifest.capital,
            &manifest.currency,
            |account| {
                format!(
                    "Promote workspace '{name}' to LIVE trading on {account}? Its {} {} \
                     allocation becomes that account's money ({}).",
                    manifest.capital,
                    manifest.currency,
                    backing.summary()
                )
            },
        )?;
        // Re-measured AFTER the prompt, like the blockers `promote` re-checks
        // under the journal lock: the backing the user confirmed goes stale
        // while they read it, and a concurrent live create could claim the
        // same balance in the meantime.
        let backing =
            ensure_allocation_available(ctx, &name, manifest.capital, &manifest.currency).await?;
        match workspaces(ctx)?.promote(&name, evidence, ctx.origin()) {
            Ok(manifest) => {
                let promoted = WorkspaceLedger::new(workspace.root(), manifest.clone())?;
                let sync =
                    super::journal_mirror::LiveSync::with_measured_backing(ctx, &promoted, backing)
                        .await?;
                let mut out = CommandOutput::key_value(
                    vec![
                        ("Workspace".to_string(), manifest.name.clone()),
                        ("Mode".to_string(), manifest.mode.to_string()),
                    ],
                    serde_json::json!({
                        "workspace": manifest.name,
                        "mode": manifest.mode.to_string(),
                        "promoted": true,
                    }),
                );
                sync.stamp(&mut out);
                Ok(out)
            }
            Err(err) => {
                if ctx.format == crate::output::OutputFormat::Table
                    && let kraken_workspace::WorkspaceError::NotPromotable { checklist, .. } = &err
                {
                    render_checklist(checklist);
                }
                Err(err.into())
            }
        }
    }
}

fn render_checklist(checklist: &kraken_workspace::promote::PromotionChecklist) {
    eprintln!(
        "promotion checklist for '{}' ({}):",
        checklist.workspace, checklist.mode
    );
    for item in &checklist.criteria {
        let mark = if item.satisfied { "ok " } else { "MISSING" };
        eprintln!("  [{mark:>7}] {} — {}", item.criterion, item.detail);
    }
    for blocker in &checklist.blockers {
        eprintln!("  blocked: {blocker}");
    }
}

/// Walk the workspace's recorded evidence for the checklist: per-experiment
/// verdicts from `lab compare`, and manual (decision-less) fills inside
/// stopped session windows.
fn gather_promotion_evidence(
    workspace: &WorkspaceLedger,
    origin: Origin,
) -> Result<kraken_workspace::promote::PromotionInputs> {
    use kraken_session::timeline::event::EventPayload;

    let scope = workspace.scope();
    let lab = kraken_lab::Lab::new(scope).with_library(workspace.root());
    let mut experiments = Vec::new();
    for experiment in lab.experiments()? {
        match lab.compare(&experiment) {
            Ok(comparison) => {
                let total_sessions = comparison.outcomes.len();
                let mut passing_sessions = 0;
                let mut passing_live_sessions = 0;
                for outcome in &comparison.outcomes {
                    if let kraken_lab::OutcomeResult::Scored { card, verdict } = &outcome.result
                        && verdict.pass
                    {
                        passing_sessions += 1;
                        if matches!(card.source, kraken_lab::ScoreSource::Live { .. }) {
                            passing_live_sessions += 1;
                        }
                    }
                }
                experiments.push(kraken_workspace::promote::ExperimentEvidence {
                    experiment,
                    total_sessions,
                    passing_sessions,
                    passing_live_sessions,
                });
            }
            // An unreadable experiment cannot carry evidence; promotion must
            // still report the rest rather than fail the evaluation.
            Err(err) => {
                tracing::warn!(experiment = %experiment, error = %err, "experiment excluded from promotion evidence");
            }
        }
    }

    let mut manual_trades_in_windows = 0usize;
    for row in kraken_workspace::session::list(scope)? {
        if row.status != kraken_workspace::session::SessionStatus::Stopped {
            continue;
        }
        let (session_id, manifest) = kraken_workspace::session::resolve(
            scope,
            &kraken_workspace::session::SessionRefSpec::Ordinal(row.session.ordinal()),
        )?;
        let timeline =
            kraken_session::session::read_window(kraken_session::session::SessionTracks {
                journal: scope.join(kraken_workspace::JOURNAL_FILE),
                session_dir: kraken_session::session::session_dir(scope, session_id.ordinal()),
                manifest,
            })
            .map_err(kraken_workspace::WorkspaceError::from)?;
        let mut decided = std::collections::HashSet::new();
        let mut fills = Vec::new();
        for event in &timeline.events {
            match &event.payload {
                EventPayload::Decision(decision) => {
                    if let Some(order_id) = &decision.order_id {
                        decided.insert(order_id.clone());
                    }
                }
                EventPayload::Account(record) => {
                    if let kraken_paper::spot::AccountEvent::OrderFilled { trade } = &record.event {
                        fills.push(trade.order_id.clone());
                    }
                }
                EventPayload::Market(_) => {}
            }
        }
        manual_trades_in_windows += fills
            .iter()
            .filter(|id| !decided.contains(id.as_str()))
            .count();
    }

    let active_session = kraken_workspace::session::active(scope)?.is_some();
    let open_paper_orders = if active_session {
        0
    } else {
        PaperAccount::open_at(scope.join(kraken_workspace::JOURNAL_FILE), origin)?
            .state()?
            .open_orders()
            .len()
    };

    Ok(kraken_workspace::promote::PromotionInputs {
        experiments,
        manual_trades_in_windows,
        active_session,
        open_paper_orders,
    })
}

impl Execute for Report {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Target::Named(name) = target(ctx, self.name.as_deref())? else {
            return Err(KrakenError::Validation(
                "'default' is the real Kraken account; its equity lives at the venue — use \
                 'kraken workspace status'. Name a workspace: kraken workspace report <name>."
                    .to_string(),
            ));
        };
        let (workspace, acting) = addressed(ctx, &name)?;
        let ctx = &acting;

        // Levelled before the journal opens for the read: terminal venue
        // orders the sync folds must show up in the rows, ledger facts, and
        // equity assembled below.
        let read = WorkspaceRead::prepare(ctx, &workspace).await?;
        let (runs, running) = gather_run_rows(&workspace)?;
        let ledger = scan_journal_ledger(workspace.scope())?;
        // Valuation is injected here, at the network boundary — the crate
        // assembling the report stays offline.
        let account = PaperAccount::open_at(workspace.journal(), ctx.origin())?;
        let live_since = account.live_since();
        let state = account.into_state()?;
        let valuation = paper::value_account(ctx, &state).await;
        let drift = ledger
            .last_reconciled
            .as_ref()
            .map(|snapshot| kraken_workspace::session::drift(state.balances(), &snapshot.balances));

        let report = kraken_workspace::report::assemble(
            workspace.manifest(),
            kraken_workspace::report::ReportInputs {
                sessions: runs,
                running,
                manual_fills: ledger.manual_fills,
                reset_epochs: ledger.reset_epochs,
                live_since,
                equity: Some((valuation.value, valuation.is_complete())),
                drift,
            },
        );
        let mut out = report_output(&report)?;
        read.stamp(&mut out);
        Ok(out)
    }
}

/// Per-run rows from the scorecard anchor, verbatim — the report can never
/// disagree with `explain pnl`. A run that cannot be scored is an error row.
fn gather_run_rows(
    workspace: &WorkspaceLedger,
) -> Result<(Vec<kraken_workspace::report::SessionRow>, Option<String>)> {
    use kraken_workspace::{report::SessionRow, session::SessionStatus};

    let scope = workspace.scope();
    let lab = kraken_lab::Lab::new(scope).with_library(workspace.root());
    let mut rows = Vec::new();
    let mut running = None;
    for record in kraken_workspace::session::list(scope)? {
        match record.status {
            SessionStatus::Recording => {
                // Disclosed and excluded: an open window has no anchor yet.
                running.get_or_insert(record.session.to_string());
            }
            SessionStatus::Stopped => {
                let row = match lab.score(record.session.ordinal(), record.experiment.as_deref()) {
                    Ok(scored) => SessionRow {
                        session: record.session.to_string(),
                        label: record.label,
                        experiment: record.experiment,
                        status: record.status,
                        opening_equity: Some(scored.card.anchor.starting_balance),
                        closing_equity: Some(scored.card.anchor.final_value),
                        pnl: Some(scored.card.anchor.total_pnl),
                        fills: Some(scored.card.trades.fills),
                        manual_trades: Some(scored.card.trades.fills - scored.card.trades.decided),
                        verdict: scored.judged.map(|judged| judged.verdict.pass),
                        error: None,
                    },
                    Err(err) => error_row(&record, format!("{}: {err}", err.category())),
                };
                rows.push(row);
            }
            SessionStatus::Aborted => rows.push(error_row(
                &record,
                "aborted — the window never closed, so there is no summary to anchor on"
                    .to_string(),
            )),
            SessionStatus::Damaged => rows.push(error_row(
                &record,
                record
                    .note
                    .clone()
                    .unwrap_or_else(|| "damaged session.json".to_string()),
            )),
        }
    }
    Ok((rows, running))
}

fn error_row(
    record: &kraken_workspace::session::SessionRecord,
    error: String,
) -> kraken_workspace::report::SessionRow {
    kraken_workspace::report::SessionRow {
        session: record.session.to_string(),
        label: record.label.clone(),
        experiment: record.experiment.clone(),
        status: record.status,
        opening_equity: None,
        closing_equity: None,
        pnl: None,
        fills: None,
        manual_trades: None,
        verdict: None,
        error: Some(error),
    }
}

/// One lock-free pass over the journal for the ledger facts the report
/// discloses: fills outside any session window, reset epochs, and the last
/// venue reconciliation snapshot.
struct JournalLedger {
    manual_fills: usize,
    reset_epochs: usize,
    last_reconciled: Option<kraken_paper::spot::VenueSnapshot>,
}

fn scan_journal_ledger(scope: &std::path::Path) -> Result<JournalLedger> {
    use kraken_paper::spot::{AccountEvent, account::AccountRecord};
    use kraken_recording::{JsonlSource, Source};
    use kraken_session::session::{START_MARKER, STOP_MARKER};

    let mut ledger = JournalLedger {
        manual_fills: 0,
        reset_epochs: 0,
        last_reconciled: None,
    };
    let journal = scope.join(kraken_workspace::JOURNAL_FILE);
    let Some(source) = JsonlSource::<AccountRecord>::open(journal) else {
        return Ok(ledger);
    };
    let mut open_windows = std::collections::HashSet::new();
    for record in source.read()? {
        match &record.event {
            AccountEvent::Command(entry) => {
                if let Some(run) = &entry.session {
                    if entry.name == START_MARKER {
                        open_windows.insert(run.clone());
                    } else if entry.name == STOP_MARKER {
                        open_windows.remove(run);
                    }
                }
            }
            AccountEvent::OrderFilled { .. } if open_windows.is_empty() => {
                ledger.manual_fills += 1;
            }
            AccountEvent::Reset(_) => ledger.reset_epochs += 1,
            AccountEvent::Reconciled(snapshot) => {
                ledger.last_reconciled = Some(snapshot.clone());
            }
            _ => {}
        }
    }
    Ok(ledger)
}

fn report_output(report: &kraken_workspace::report::WorkspaceReport) -> Result<CommandOutput> {
    let dash = || "—".to_string();
    let rows: Vec<Vec<String>> = report
        .sessions
        .iter()
        .map(|row| {
            vec![
                row.session.clone(),
                row.label.clone().unwrap_or_else(dash),
                row.status.to_string(),
                row.pnl.map_or_else(dash, |p| format!("{p:+}")),
                row.fills.map_or_else(dash, |f| f.to_string()),
                row.verdict
                    .map_or_else(dash, |pass| if pass { "pass" } else { "fail" }.to_string()),
                row.error.clone().unwrap_or_default(),
            ]
        })
        .collect();
    let headers = [
        "Session", "Label", "Status", "P&L", "Fills", "Verdict", "Error",
    ]
    .map(String::from)
    .to_vec();
    let mut footer = vec![
        format!(
            "{} ({}) — {} {} {}, equity {}, sessions P&L {:+}",
            report.workspace,
            report.mode,
            match report.mode {
                WorkspaceMode::Paper => "capital",
                WorkspaceMode::Live => "allocation",
            },
            report.capital,
            report.currency,
            report
                .equity
                .map_or_else(dash, |e| format!("{e} {}", report.currency)),
            report.sessions_pnl,
        ),
        format!(
            "manual fills outside windows: {}; reset epochs: {}",
            report.manual.fills, report.reset_epochs
        ),
    ];
    footer.extend(report.caveats.iter().map(|c| format!("caveat: {c}")));
    Ok(CommandOutput::records(serde_json::to_value(report)?, headers, rows).with_footer(footer))
}

delegate_execute!(WorkspaceCommand {
    Create,
    List,
    Show,
    Status,
    Balance,
    Reset,
    Promote,
    Report
});

#[cfg(test)]
mod tests {
    mod fee_copy;

    use super::*;
    use crate::commands::{
        attribution,
        test_support::{admitted_at, parse, venue_ctx},
    };

    fn create(root: &std::path::Path, name: &str, mode: WorkspaceMode) {
        Workspaces::new(root)
            .create(
                CreateSpec {
                    name: name.parse().unwrap(),
                    capital: Decimal::ONE_THOUSAND,
                    currency: "USD".into(),
                    mode,
                    fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                    slippage_rate: Decimal::ZERO,
                    allowed_pairs: None,
                },
                Origin::Cli,
            )
            .unwrap();
    }

    /// `workspace show/status/balance/report/promote <name>` act on the account
    /// they name, so their requests carry its mode — not the mode of the
    /// workspace the command happens to run in.
    #[test]
    fn a_named_workspace_is_acted_on_in_its_own_mode() {
        let root = tempfile::tempdir().unwrap();
        create(root.path(), "prod", WorkspaceMode::Live);
        create(root.path(), "sim", WorkspaceMode::Paper);
        let ctx = admitted_at(
            &venue_ctx("https://127.0.0.1:9".into(), "test-api-key"),
            root.path(),
            Some("prod"),
        );
        for argv in [
            ["workspace", "show", "sim"],
            ["workspace", "balance", "sim"],
            ["workspace", "promote", "sim"],
        ] {
            let ctx = attribution::for_command(&ctx, &parse(&argv)).unwrap();

            let (workspace, acting) = addressed(&ctx, &"sim".parse().unwrap()).unwrap();

            assert_eq!(workspace.mode(), WorkspaceMode::Paper);
            let mode = ("X-Kraken-Mode".to_owned(), "paper".to_owned());
            assert!(
                acting.venues.attribution_headers().contains(&mode),
                "{argv:?}"
            );
        }
    }

    /// A person who answers the prompt gets the whole briefing, whatever `-o`
    /// says.
    #[test]
    fn a_person_answering_the_prompt_gets_the_whole_briefing() {
        assert!(briefs_in_prose(OutputFormat::Json, true));
        assert!(briefs_in_prose(OutputFormat::Table, false));
        assert!(!briefs_in_prose(OutputFormat::Json, false));
    }

    /// The briefing names the account the prompt asks about.
    #[test]
    fn the_briefing_names_a_custom_host_as_possibly_real_money() {
        let account = AccountEndpoint::at("https://127.0.0.1:1");
        let briefing = live_workspace_briefing(&account, "prod", Decimal::ONE_HUNDRED, "USD");
        assert!(
            briefing
                .contains(" on the account at 127.0.0.1 (custom endpoint; may be real money)\n"),
            "{briefing}"
        );
        assert!(!briefing.contains("Kraken account"), "{briefing}");
    }

    /// Regression: a Spot override on another host was still asked about as
    /// the configured Kraken account.
    #[tokio::test]
    async fn a_live_create_on_a_custom_host_names_that_host_in_its_prompt() {
        // A terminal would show the prompt and wait.
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return;
        }
        let server = wiremock::MockServer::start().await;
        crate::commands::test_support::mount_balance(&server, "1000.00").await;
        let root = tempfile::tempdir().unwrap();
        let ctx = AppContext {
            force: false,
            ..admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None)
        };

        let err = parse(&[
            "workspace",
            "create",
            "prod",
            "--capital",
            "100",
            "--mode",
            "live",
        ])
        .execute(&ctx)
        .await
        .unwrap_err();

        assert!(
            err.to_string().contains(
                "Create LIVE workspace 'prod' on the account at 127.0.0.1 (custom endpoint; may \
                 be real money)?"
            ),
            "{err}"
        );
    }

    /// With no person to prompt, the live briefing is one structured warning,
    /// so `-o json` keeps merged stderr to JSON lines.
    #[tokio::test]
    async fn a_confirmed_live_create_briefs_in_one_structured_warning() {
        let server = wiremock::MockServer::start().await;
        crate::commands::test_support::mount_balance(&server, "1000.00").await;
        let root = tempfile::tempdir().unwrap();
        let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);
        let create = parse(&[
            "workspace",
            "create",
            "prod",
            "--capital",
            "100",
            "--mode",
            "live",
        ]);

        let (created, events) = crate::commands::test_support::logged(create.execute(&ctx)).await;

        created.unwrap();
        let warnings: Vec<_> = events
            .iter()
            .filter(|event| event["target"] == REAL_MONEY_TARGET)
            .collect();
        assert_eq!(warnings.len(), 1, "{events:#?}");
        assert_eq!(warnings[0]["level"], "WARN");
        let fields = &warnings[0]["fields"];
        assert_eq!(fields["workspace"], "prod");
        assert_eq!(fields["allocation"], "100");
        assert_eq!(fields["currency"], "USD");
        assert_eq!(fields["custom_host"], "127.0.0.1");
        assert!(
            fields["message"]
                .as_str()
                .unwrap()
                .starts_with("live workspace on the account at 127.0.0.1 (custom endpoint;"),
            "{fields}"
        );
    }

    /// Regression: `workspace create --currency XBT` measured the claim against
    /// the venue's BTC under its old code, so the account held 0.
    #[tokio::test]
    async fn a_legacy_currency_is_measured_against_its_modern_balance() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "error": [],
                "result": { "ZUSD": "1000.00", "XXBT": "0.5" }
            })))
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);

        let backing =
            ensure_allocation_available(&ctx, &"sats".parse().unwrap(), Decimal::new(1, 1), "XBT")
                .await
                .unwrap();

        assert_eq!(backing.asset, "BTC");
        assert_eq!(backing.account, Some(Decimal::new(5, 1)));
    }

    #[tokio::test]
    async fn default_workspace_balance_hides_exact_zero_venue_rows() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "error": [],
                "result": { "ZUSD": "0.0000", "XXBT": "0.0000000001" }
            })))
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);

        let out = parse(&["workspace", "balance", "--hide-zero"])
            .execute(&ctx)
            .await
            .unwrap();

        assert_eq!(out.data, serde_json::json!({ "BTC": Decimal::new(1, 10) }));
    }

    /// `paper balance` aliases `workspace balance`, so both drop the same rows.
    #[tokio::test]
    async fn named_and_paper_balance_hide_only_exact_zero_rows() {
        use kraken_paper::spot::{AccountEvent, VenueSnapshot};
        let root = tempfile::tempdir().unwrap();
        create(root.path(), "sim", WorkspaceMode::Paper);
        let scope: WorkspaceName = "sim".parse().unwrap();
        let mut account = PaperAccount::open_at(
            Workspaces::new(root.path()).journal_path(&scope),
            Origin::Cli,
        )
        .unwrap();
        let snapshot = AccountEvent::Reconciled(VenueSnapshot {
            balances: [
                ("USD".into(), Decimal::ONE_THOUSAND),
                ("BTC".into(), Decimal::new(0, 4)),
            ]
            .into(),
            complete: true,
            anchor: None,
        });
        account.append(&account.stamp(vec![snapshot])).unwrap();
        drop(account);
        let ctx = admitted_at(
            &venue_ctx("https://127.0.0.1:9".into(), "test-api-key"),
            root.path(),
            Some("sim"),
        );

        let shown = parse(&["workspace", "balance", "sim"])
            .execute(&ctx)
            .await
            .unwrap();
        assert!(shown.data["balances"].get("BTC").is_some());
        for argv in [
            &["workspace", "balance", "sim", "--hide-zero"][..],
            &["paper", "balance", "sim", "--hide-zero"],
            &["paper", "balance", "--hide-zero"],
        ] {
            let hidden = parse(argv).execute(&ctx).await.unwrap();
            let balances = hidden.data["balances"].as_object().unwrap();
            assert_eq!(balances.keys().collect::<Vec<_>>(), ["USD"], "{argv:?}");
            assert_eq!(hidden.rows.len(), 1, "{argv:?}");
        }
    }
}
