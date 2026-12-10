//! `kraken paper`: a thin adapter over [`SpotPaper`]. Each verb converts its
//! input, makes one facade call, and renders the result; the mode-routed order
//! verbs reach the same facade through the `*_on_workspace` entry points.

mod input;
mod quotes;
mod render;

use super::Execute;
use crate::{
    cli::AppContext,
    errors::{KrakenError, Result},
    output::CommandOutput,
    session,
    session::decision::DecisionKind,
};
pub(crate) use input::RoutedOrder;
use kraken_contract::paper::{
    Balance, Buy, Cancel, CancelAll, History, Init, Orders, PaperCommand, PaperTradeCommand, Reset,
    Sell, Status,
};
use kraken_core::OrderSide;
use kraken_paper::{
    OrderId,
    spot::{
        CommandEntry, FillSource, Journal, PaperState, Placement, SpotPaper, SpotQuotes, Valuation,
    },
};
use kraken_session::manifest::SessionManifest;
use kraken_types::TxId;
use kraken_workspace::{
    ledger::WorkspaceLedger,
    receipt::{AllOrdersCancelled, OrderCancelled, OrderReceipt, PaperPlacement},
    session::SessionId,
};
pub(crate) use quotes::PaperQuotes;
use std::path::{Path, PathBuf};

type Paper = SpotPaper<PaperQuotes>;

/// The conventional workspace behind the bare paper family — a normal
/// workspace, just implicitly named, so the global account stays a real
/// contract-carrying account.
pub(crate) const GLOBAL_PAPER_WORKSPACE: &str = "global";

/// The paper family always addresses a paper workspace — unlike the
/// `workspace` verbs it never falls back to the real account. With no name
/// and no active workspace it uses the global paper account, said out loud:
/// an implicit target must never be a silent one.
fn paper_target(name: Option<String>, ctx: &AppContext) -> String {
    name.or_else(|| ctx.workspace.clone()).unwrap_or_else(|| {
        warn_global_account();
        GLOBAL_PAPER_WORKSPACE.to_string()
    })
}

/// The contract whose pair policy governs this trade: the active workspace's,
/// or the global paper account's for bare invocations.
fn trade_policy(ctx: &AppContext) -> Result<Option<kraken_workspace::WorkspaceManifest>> {
    if let Some(workspace) = ctx.ledger()?.workspace() {
        return Ok(Some(workspace.manifest().clone()));
    }
    let name: kraken_workspace::WorkspaceName = GLOBAL_PAPER_WORKSPACE.parse()?;
    let workspaces = kraken_workspace::Workspaces::new(ctx.config_root()?);
    Ok(Some(workspaces.manifest(&name)?))
}

fn warn_global_account() {
    tracing::warn!(
        workspace = GLOBAL_PAPER_WORKSPACE,
        "no workspace set: using the global paper account; name one or set KRAKEN_WORKSPACE"
    );
}

/// The scope root for bare paper trading: the global paper account's tree,
/// verified — trading never auto-creates an account, so an unfunded global
/// account refuses with the init hint instead of conjuring a journal.
fn global_paper_base(ctx: &AppContext) -> Result<std::path::PathBuf> {
    let base = ctx.config_root()?;
    let name: kraken_workspace::WorkspaceName = GLOBAL_PAPER_WORKSPACE.parse()?;
    if let Err(err) = kraken_workspace::Workspaces::new(base).ensure_exists(&name) {
        return Err(match err {
            kraken_workspace::WorkspaceError::NotFound(_) => KrakenError::Validation(
                "No workspace set and no global paper account yet. Run 'kraken paper init \
                 --fee-rate <rate>' first, or set KRAKEN_WORKSPACE."
                    .into(),
            ),
            other => other.into(),
        });
    }
    warn_global_account();
    Ok(kraken_workspace::workspace_dir(base, &name))
}

/// The journal of the account rooted at `base`, written as this front-end.
fn journal_at(ctx: &AppContext, base: &Path) -> Journal {
    Journal::new(global_events_path(base), ctx.origin())
}

/// The account rooted at `base`, priced as that scope's own commands are.
fn paper_at(ctx: &AppContext, base: &Path) -> Result<Paper> {
    Ok(SpotPaper::new(
        journal_at(ctx, base),
        PaperQuotes::for_scope(ctx, base)?,
    ))
}

/// [`paper_at`] for a caller that already read the scope's active session.
fn paper_during(
    ctx: &AppContext,
    base: &Path,
    active: Option<&(SessionId, SessionManifest)>,
) -> Result<Paper> {
    Ok(SpotPaper::new(
        journal_at(ctx, base),
        PaperQuotes::for_session(ctx, base, active)?,
    ))
}

// --- The mode-routed surface: the order verbs run these same facade calls
// under the workspace the command was admitted to, so one implementation serves
// both vocabularies.

/// One routed order against a paper workspace: the same place → failure-audit
/// transaction the paper verbs run, under the order verbs' receipt.
pub(crate) async fn place_routed_order(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
    order: RoutedOrder<'_>,
    cost: Option<kraken_fees::OrderCost>,
) -> Result<CommandOutput> {
    let base = workspace.scope();
    let active = kraken_workspace::session::active(base)?;
    warn_when_no_active_session(active.as_ref());
    // The scope's active session owns the pricing context: a replay session's
    // trades fill off its tape, never live REST.
    let paper = paper_during(ctx, base, active.as_ref())?;
    let decisions = order
        .reason
        .map(|_| reason_target_during(base, active.as_ref()));
    let result = place(
        &order,
        Some(workspace.manifest()),
        decisions.as_deref(),
        input::routed_entry(&order),
        &paper,
    )
    .await;
    if let Err(err) = &result {
        journal_at(ctx, base).record_failure(input::routed_entry(&order), err.category());
    }
    let mut receipt = OrderReceipt::from(&result?);
    receipt.cost = cost.map(kraken_workspace::receipt::CostOutcome::Estimated);
    let mut out = CommandOutput::own_table(&receipt)?;
    stamp_fill_scope(&mut out, active.as_ref(), Some(workspace.name().as_ref()));
    Ok(out)
}

/// `--validate` in a paper workspace: the decide path — params, pair policy,
/// funds, market pricing — committing nothing.
pub(crate) async fn validate_routed_order(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
    order: RoutedOrder<'_>,
) -> Result<()> {
    let base = workspace.scope();
    let request = input::engine_request(&order, Some(workspace.manifest()))?;
    // A crossing limit prices too, so every kind decides off the scope's quotes:
    // a replay session's tape, never live REST.
    paper_at(ctx, base)?.trade().validate(&request).await?;
    Ok(())
}

pub(crate) async fn cancel_on_workspace(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
    order_id: &TxId,
    reason: Option<&str>,
) -> Result<CommandOutput> {
    let base = workspace.scope();
    let entry = CommandEntry {
        order_id: Some(order_id.to_string()),
        ..input::named("cancel")
    };
    let active = kraken_workspace::session::active(base)?;
    let decisions = reason.map(|_| reason_target_during(base, active.as_ref()));
    let paper = paper_during(ctx, base, active.as_ref())?;
    let order_id = OrderId::from(order_id);
    execute_cancel(&order_id, entry, paper, decisions.as_deref(), reason).await
}

pub(crate) async fn cancel_all_on_workspace(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
) -> Result<CommandOutput> {
    let paper = paper_at(ctx, workspace.scope())?;
    execute_cancel_all(input::named("cancel_all"), paper).await
}

/// A workspace's open orders. `FillSource::Venue` reads a live workspace's
/// reconciled mirror, so the simulator never gets to layer a fill on top.
pub(crate) async fn orders_on_workspace(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
    source: FillSource,
) -> Result<CommandOutput> {
    let paper = paper_at(ctx, workspace.scope())?;
    execute_orders(input::named("orders"), paper, source).await
}

/// A workspace's realised trades. Under `FillSource::Venue` every row is a real
/// execution reconciliation folded in, so nothing here was invented locally.
pub(crate) async fn history_on_workspace(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
    source: FillSource,
) -> Result<CommandOutput> {
    let paper = paper_at(ctx, workspace.scope())?;
    execute_history(input::named("history"), paper, source).await
}

impl Execute for Init {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        kraken_contract::workspace::Create {
            name: paper_target(self.name, ctx),
            capital: self.capital,
            currency: self.currency,
            mode: kraken_contract::domain_values::WorkspaceMode::Paper,
            fees: self.fees,
            slippage_rate: self.slippage_rate,
            allow_pairs: None,
        }
        .execute(ctx)
        .await
    }
}

impl Execute for Reset {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        kraken_contract::workspace::Reset {
            name: Some(paper_target(self.name, ctx)),
            capital: self.capital,
            currency: self.currency,
            fees: self.fees,
            slippage_rate: self.slippage_rate,
        }
        .execute(ctx)
        .await
    }
}

impl Execute for Balance {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        kraken_contract::workspace::Balance {
            name: Some(paper_target(self.name, ctx)),
            hide_zero: self.hide_zero,
        }
        .execute(ctx)
        .await
    }
}

impl Execute for Status {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        kraken_contract::workspace::Status {
            name: Some(paper_target(self.name, ctx)),
        }
        .execute(ctx)
        .await
    }
}

/// Resolves the scoped journal; an unfunded flat account remains epoch-less.
pub(crate) fn global_events_path(base: &Path) -> std::path::PathBuf {
    base.join(kraken_workspace::JOURNAL_FILE)
}

pub(crate) async fn execute(cmd: &PaperTradeCommand, ctx: &AppContext) -> Result<CommandOutput> {
    // The scope root is resolved once here and threaded down: every path the
    // command touches (journal, decision logs, replay tapes) must live in the
    // same tree, so no handler may re-derive it.
    let ambient_global = ctx.workspace.is_none();
    let base = if ambient_global {
        global_paper_base(ctx)?
    } else {
        ctx.ledger()?.scope().to_path_buf()
    };
    let mut result = cmd.transact(input::entry_for(cmd), ctx, &base).await;
    if let Err(err) = &result {
        journal_at(ctx, &base).record_failure(input::entry_for(cmd), err.category());
    }
    // An implicit target is loud in the payload too, not just on stderr.
    if let (Ok(output), true) = (result.as_mut(), ambient_global) {
        output.stamp_workspace(GLOBAL_PAPER_WORKSPACE);
    }
    result
}

impl Execute for PaperCommand {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match self {
            Self::Init(cmd) => cmd.execute(ctx).await,
            Self::Reset(cmd) => cmd.execute(ctx).await,
            Self::Balance(cmd) => cmd.execute(ctx).await,
            Self::Status(cmd) => cmd.execute(ctx).await,
            Self::Trade(cmd) => execute(&cmd, ctx).await,
        }
    }
}

/// Runs one trade command against the scope's journal. Each impl resolves its
/// own quotes, after any refusal its input can raise first.
trait Transact {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput>;
}

impl Transact for Buy {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        execute_trade(
            input::paper_request(&self.trade, OrderSide::Buy),
            ctx,
            base,
            entry,
        )
        .await
    }
}

impl Transact for Sell {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        execute_trade(
            input::paper_request(&self.trade, OrderSide::Sell),
            ctx,
            base,
            entry,
        )
        .await
    }
}

impl Transact for Orders {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        // Always simulated: `paper orders` is refused against a live ledger.
        let paper = paper_at(ctx, base)?;
        execute_orders(entry, paper, FillSource::Simulated).await
    }
}

impl Transact for Cancel {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        let paper = paper_at(ctx, base)?;
        execute_cancel(
            &OrderId::from(self.order_id.as_str()),
            entry,
            paper,
            None,
            None,
        )
        .await
    }
}

impl Transact for CancelAll {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        execute_cancel_all(entry, paper_at(ctx, base)?).await
    }
}

impl Transact for History {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        // Always simulated: `paper history` is refused against a live ledger.
        let paper = paper_at(ctx, base)?;
        execute_history(entry, paper, FillSource::Simulated).await
    }
}

/// `Transact` delegation for the moved enum — same reason as
/// `delegate_execute!`: the type is `kraken_contract`'s, so a derive cannot
/// reach it.
impl Transact for PaperTradeCommand {
    async fn transact(
        &self,
        entry: CommandEntry,
        ctx: &AppContext,
        base: &Path,
    ) -> Result<CommandOutput> {
        match self {
            Self::Buy(cmd) => cmd.transact(entry, ctx, base).await,
            Self::Sell(cmd) => cmd.transact(entry, ctx, base).await,
            Self::Orders(cmd) => cmd.transact(entry, ctx, base).await,
            Self::Cancel(cmd) => cmd.transact(entry, ctx, base).await,
            Self::CancelAll(cmd) => cmd.transact(entry, ctx, base).await,
            Self::History(cmd) => cmd.transact(entry, ctx, base).await,
        }
    }
}

/// One order through the facade, then its rationale: the transaction both
/// trading surfaces share, with the envelope left to the caller.
async fn place(
    order: &RoutedOrder<'_>,
    policy: Option<&kraken_workspace::WorkspaceManifest>,
    decisions: Option<&Path>,
    entry: CommandEntry,
    paper: &Paper,
) -> Result<Placement> {
    let request = input::engine_request(order, policy)?;
    let placement = paper.trade().place(entry, &request).await?;
    if let (Some(path), Some(reason)) = (decisions, order.reason) {
        // Best-effort: the order is already durably logged, and reporting a
        // placed order as an error would invite a duplicate retry.
        match &placement {
            Placement::Limit { order: placed } => {
                if let Err(e) =
                    log_decision_at(path, order.side, order.pair, placed.id.as_str(), reason)
                {
                    tracing::warn!(order_id = %placed.id, error = %e, "limit order placed but decision-log append failed");
                }
            }
            Placement::Filled { trade, .. } => {
                if let Err(e) = log_decision_at(
                    path,
                    order.side,
                    order.pair,
                    trade.order_id.as_str(),
                    reason,
                ) {
                    tracing::warn!(order_id = %trade.order_id, error = %e, "fill logged but decision-log append failed");
                }
            }
        }
    }
    Ok(placement)
}

async fn execute_trade(
    order: RoutedOrder<'_>,
    ctx: &AppContext,
    base: &Path,
    entry: CommandEntry,
) -> Result<CommandOutput> {
    let policy = trade_policy(ctx)?;
    // One probe, before the trade: its pricing, rationale and receipt name the
    // same session, and a failing probe cannot orphan a placed trade's reason.
    let active = kraken_workspace::session::active(base)?;
    let paper = paper_during(ctx, base, active.as_ref())?;
    warn_when_no_active_session(active.as_ref());
    let decisions = order
        .reason
        .map(|_| reason_target_during(base, active.as_ref()));
    let placement = place(&order, policy.as_ref(), decisions.as_deref(), entry, &paper).await?;
    let mut out = CommandOutput::own_table(&PaperPlacement(placement))?;
    stamp_fill_scope(
        &mut out,
        active.as_ref(),
        policy.as_ref().map(|manifest| manifest.name.as_str()),
    );
    Ok(out)
}

/// Where a simulated fill landed, as `explain pnl` stamps it: the scope's
/// recording session (`none` outside one) and its workspace.
fn stamp_fill_scope(
    out: &mut CommandOutput,
    active: Option<&(SessionId, SessionManifest)>,
    workspace: Option<&str>,
) {
    out.stamp_session(&active.map_or_else(
        || "none".to_owned(),
        |(session_id, _)| session_id.to_string(),
    ));
    if let Some(workspace) = workspace {
        out.stamp_workspace(workspace);
    }
}

async fn execute_cancel(
    order_id: &OrderId,
    entry: CommandEntry,
    paper: Paper,
    decisions: Option<&Path>,
    reason: Option<&str>,
) -> Result<CommandOutput> {
    let order = paper.trade().cancel(entry, order_id).await?;
    if let (Some(path), Some(reason)) = (decisions, reason) {
        // Best-effort, matching the order path: the cancel is already durably
        // committed, and reporting it as an error would invite a retry.
        if let Err(e) = log_cancel_at(path, Some(&order.pair), order.id.as_str(), reason) {
            tracing::warn!(order_id = %order.id, error = %e, "order cancelled but decision-log append failed");
        }
    }
    CommandOutput::own_table(&OrderCancelled::Simulated(order))
}

async fn execute_cancel_all(entry: CommandEntry, paper: Paper) -> Result<CommandOutput> {
    let cancelled = paper.trade().cancel_all(entry).await?;
    CommandOutput::own_table(&AllOrdersCancelled::Simulated(cancelled.len()))
}

async fn execute_orders(
    entry: CommandEntry,
    paper: Paper,
    source: FillSource,
) -> Result<CommandOutput> {
    let orders = paper.account().orders(entry, source).await?;
    render::open_orders(&orders, source)
}

async fn execute_history(
    entry: CommandEntry,
    paper: Paper,
    source: FillSource,
) -> Result<CommandOutput> {
    let history = paper.account().history(entry, source).await?;
    render::history(&history, source)
}

/// Value a ledger. Under `FillSource::Venue` price movement is not turned into
/// simulated fills — a live workspace's fills come from reconciliation.
pub(crate) async fn execute_status(
    entry: CommandEntry,
    paper: Paper,
    source: FillSource,
) -> Result<CommandOutput> {
    let status = paper.account().status(entry, source).await?;
    render::status(&status, source)
}

/// An account's value at live market prices in its starting currency.
pub(crate) async fn value_account(ctx: &AppContext, state: &PaperState) -> Valuation {
    PaperQuotes::live(ctx).value(state).await
}

/// A free function, not `From`: both types now live in other crates, so the
/// orphan rule forbids the impl — and the mapping is command-layer policy
/// anyway (which decision a trade records is this front-end's call).
fn decision_for_side(side: OrderSide) -> DecisionKind {
    match side {
        OrderSide::Buy => DecisionKind::Buy,
        OrderSide::Sell => DecisionKind::Sell,
    }
}

/// Where a rationale lands in this scope: the ACTIVE session's own decision log
/// when one is recording — the log `read_window` joins to fills — else
/// beside the journal, disclosed as run-less rationale. Never refuses: a
/// reason always has somewhere honest to go.
pub(crate) fn reason_target(scope: &Path) -> Result<PathBuf> {
    let active = kraken_workspace::session::active(scope)?;
    Ok(reason_target_during(scope, active.as_ref()))
}

/// [`reason_target`] for a caller that already read the scope's active session.
fn reason_target_during(scope: &Path, active: Option<&(SessionId, SessionManifest)>) -> PathBuf {
    match active {
        Some((session_id, _)) => {
            kraken_session::session::session_decisions_path(scope, session_id.ordinal())
        }
        None => scope.join(kraken_workspace::DECISIONS_FILE),
    }
}

/// A paper buy/sell with no session recording lands on the account but inside
/// no session window, so `run show`, `explain pnl`, and `lab score` will never
/// attribute it. Warn — a trade meant for a session must not be silently
/// orphaned onto a stopped or aborted one. Advisory only: trading the account
/// without a run is a supported flow, so this never refuses.
fn warn_when_no_active_session(active: Option<&(SessionId, SessionManifest)>) {
    if active.is_none() {
        tracing::warn!(
            "no active session; this trade is recorded on the account but not in any session \
             window — start one with 'kraken session start' to capture it"
        );
    }
}

/// A trade's rationale (`DecisionKind::Buy`/`Sell`), keyed by its order's id
/// and pair.
pub(crate) fn log_decision_at(
    path: &Path,
    side: OrderSide,
    pair: &str,
    order_id: &str,
    reason: &str,
) -> Result<()> {
    session::decision::append(
        path,
        decision_for_side(side),
        Some(pair.to_string()),
        reason.to_string(),
        Some(order_id.to_string()),
    )?;
    Ok(())
}

/// A cancel's rationale (`DecisionKind::Cancel`), keyed by the cancelled
/// order's id. A live cancel names an order but no pair.
pub(crate) fn log_cancel_at(
    path: &Path,
    pair: Option<&str>,
    order_id: &str,
    reason: &str,
) -> Result<()> {
    session::decision::append(
        path,
        DecisionKind::Cancel,
        pair.map(str::to_owned),
        reason.to_string(),
        Some(order_id.to_string()),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{admitted_at, offline_ctx, parse, ticker_row};
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

    /// Paper moves no real funds, so it signs nothing: a keyless buy fills
    /// off public prices alone.
    #[tokio::test]
    async fn a_keyless_paper_trade_sends_only_public_requests() {
        let server = MockServer::start().await;
        Mock::given(path("/0/public/Ticker"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "error": [], "result": { "XXBTZUSD": ticker_row("50010", "50000") }
            })))
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        kraken_workspace::Workspaces::new(root.path())
            .create(
                kraken_workspace::CreateSpec {
                    name: "sim".parse().unwrap(),
                    capital: rust_decimal::Decimal::ONE_THOUSAND,
                    currency: "USD".into(),
                    mode: kraken_workspace::WorkspaceMode::Paper,
                    fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                    slippage_rate: rust_decimal::Decimal::ZERO,
                    allowed_pairs: None,
                },
                kraken_paper::spot::account::Origin::Cli,
            )
            .unwrap();
        let ctx = admitted_at(
            &offline_ctx(Some(server.uri()), None),
            root.path(),
            Some("sim"),
        );

        parse(&["paper", "buy", "BTCUSD", "0.001"])
            .execute(&ctx)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert!(!requests.is_empty(), "the fill was priced at the venue");
        assert!(
            requests
                .iter()
                .all(|request| request.url.path().starts_with("/0/public/")),
            "{requests:?}"
        );
    }
}
