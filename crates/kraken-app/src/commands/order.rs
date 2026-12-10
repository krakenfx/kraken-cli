//! Spot trading commands.
//!
//! The command *shapes* live in [`kraken_contract::order`]; the work of
//! executing them stays here.

use super::{
    Confirmation, Execute,
    journal_mirror::{self, LiveSync, Reconciled},
};
use crate::{
    cli::AppContext,
    errors::{CancelFailure, KrakenError, Result},
    output::{CommandOutput, published_json},
};
use kraken_contract::{
    json_input::JsonInput,
    order::{
        Amend, Batch, Buy, Cancel, CancelAfter, CancelAll, CancelBatch, CancelTarget, Edit,
        OrderCommand, OrderRef, OrderRequest, Sell,
    },
    tool::{Credentials, long_flag},
    value_types::AssetClass,
};
use kraken_core::{FeePreference, MarginShortfall, OrderSide, Rejection};
use kraken_fees::{CostRequest, Execution};
use kraken_paper::spot::{PaperState, SpotQuotes as _, account::PaperAccount};
use kraken_types::{
    Symbol, TxId, VenuePair,
    trade::{
        AddOrderBatchRequest, BatchOrderEntry, FillPrice, OFlag, OrderType as Type, Price,
        TimeInForce, ValidOrder,
    },
};
use kraken_workspace::{
    Ledger,
    allocation::{LedgerOrder, Reconciliation, Screened},
    backing::AccountBehind,
    ledger::{Heal, WorkspaceLedger},
    receipt::{
        AllOrdersCancelled, CancelCount, CostOutcome, OrderCancelled, OrderReceipt, ReceiptCore,
        ReceiptStatus, TradeMode, VenueCancel,
    },
};
use rust_decimal::Decimal;
use std::path::Path;

// `OrderCommand`'s variants are foreign types now, so the delegation is written
// rather than derived — see `delegate_execute!`.
delegate_execute!(OrderCommand {
    Buy,
    Sell,
    Batch,
    Amend,
    Edit,
    Cancel,
    CancelBatch,
    CancelAll,
    CancelAfter,
});

pub(super) mod spend;

impl Execute for Buy {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let order = if let Some(budget) = self.spend {
            spend::placement(self, budget, ctx).await?
        } else {
            let request = kraken_types::trade::OrderRequest::try_from(&self)?;
            Placement::new(request, self.order)?
        };
        route_order(order, ctx).await
    }

    fn validates_only(&self) -> bool {
        self.order.validate
    }
}

impl Execute for Sell {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let request = kraken_types::trade::OrderRequest::try_from(&self)?;
        route_order(Placement::new(request, self.order)?, ctx).await
    }

    fn validates_only(&self) -> bool {
        self.order.validate
    }
}

/// A validated order plus the command-only inputs Kraken's request lacks.
struct Placement {
    order: ValidOrder,
    cost: Option<kraken_fees::OrderCost>,
    asset_class: Option<AssetClass>,
    reason: Option<String>,
}

impl Placement {
    /// Validated before any sync, ticker read or venue call, whichever account
    /// it is for.
    fn new(request: kraken_types::trade::OrderRequest, args: OrderRequest) -> Result<Self> {
        let OrderRequest {
            asset_class,
            reason,
            ..
        } = args;
        Ok(Self {
            order: ValidOrder::try_from(request)?,
            cost: None,
            asset_class,
            reason,
        })
    }

    fn request(&self) -> &kraken_types::trade::OrderRequest {
        self.order.request()
    }
}

impl Execute for Batch {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Self {
            json_file,
            pair,
            asset_class,
            deadline,
            validate,
        } = self;
        let contents = ctx.local_files.json_file(&json_file).await?;
        let mut batch =
            AddOrderBatchRequest::new(pair, batch_entries(&contents)?).validate_only(validate);
        batch.deadline = deadline;
        batch.validate()?;
        let placed = ctx
            .venues
            .spot()
            .trade()
            .order_batch(&batch, asset_class)
            .await?;
        CommandOutput::field_table(&placed)
    }

    fn validates_only(&self) -> bool {
        self.validate
    }
}

impl Execute for Amend {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let amended = ctx.venues.spot().trade().order_amend(self).await?;
        CommandOutput::field_table(&amended)
    }
}

impl Execute for Edit {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let edited = ctx.venues.spot().trade().order_edit(self).await?;
        CommandOutput::field_table(&edited)
    }
}

impl Execute for Cancel {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let target = CancelTarget::try_from(&self)?;
        let reason = self.reason.as_deref();
        let ledger = ctx.ledger()?;
        match ledger {
            Ledger::Simulated(workspace) => {
                let manifest = workspace.manifest();
                let txids = match &target {
                    CancelTarget::Txids(txids) => txids.as_slice(),
                    CancelTarget::ClientOrderId(_) => {
                        return Err(manifest.unsupported("order cancel --cl-ord-id").into());
                    }
                };
                let [txid] = txids else {
                    return Err(manifest
                        .unsupported("order cancel with multiple txids")
                        .into());
                };
                super::paper::cancel_on_workspace(ctx, workspace, txid, reason).await
            }
            Ledger::Allocation(workspace) => live_cancel(target, reason, workspace, ctx).await,
            Ledger::Account(_) => master_cancel(target, reason, ledger, ctx).await,
        }
    }
}

async fn live_cancel(
    target: CancelTarget,
    reason: Option<&str>,
    workspace: &WorkspaceLedger,
    ctx: &AppContext,
) -> Result<CommandOutput> {
    let txids = match target {
        CancelTarget::Txids(txids) => txids,
        CancelTarget::ClientOrderId(_) => {
            return Err(KrakenError::Validation(format!(
                "order cancel --cl-ord-id is not supported in live workspace '{}'; cancel by \
                 venue txid so the workspace can check that it owns the order",
                workspace.name()
            )));
        }
    };
    // Reconcile before the ownership check, so an order the venue has already
    // closed is reported as closed rather than accepted for cancellation.
    let mirror = journal_mirror::open_reconciled(ctx, workspace.journal())
        .await?
        .account;
    let behind = journal_mirror::account_behind(ctx, workspace).await?;
    let (cancel, sync) =
        cancel_on_allocation(mirror, workspace, &behind, txids.as_slice(), reason, ctx).await?;
    let mut out = CommandOutput::own_table(&OrderCancelled::Venue(cancel))?;
    sync.stamp(&mut out);
    Ok(out)
}

async fn master_cancel(
    target: CancelTarget,
    reason: Option<&str>,
    ledger: &Ledger,
    ctx: &AppContext,
) -> Result<CommandOutput> {
    // Open the mirror first so local lock failure cannot follow execution.
    let mut mirror = journal_mirror::open_mirror(ledger, ctx).await?;
    let cancel = match target {
        // No txid to mirror; reconciliation closes the gap.
        CancelTarget::ClientOrderId(id) => {
            let cancel = ctx
                .venues
                .spot()
                .trade()
                .cancel(OrderRef::ClientOrderId(id.clone()))
                .await?;
            if cancel.confirmed_one()
                && let Some(reason) = reason
            {
                record_cancel_reason(ledger.scope(), &id, reason);
            }
            cancel.into()
        }
        CancelTarget::Txids(txids) => cancel_each(
            &mut mirror,
            Heal::TradeHistory,
            ledger.scope(),
            txids.as_slice(),
            reason,
            ctx,
        )
        .await?
        .into_receipt()?,
    };
    CommandOutput::own_table(&OrderCancelled::Venue(cancel))
}

/// Folds the venue's verdict once, after the sweep. `mirror` is opened and
/// `behind` read before anything is sent, so a local lock failure cannot
/// follow execution.
async fn cancel_on_allocation(
    mut mirror: PaperAccount,
    workspace: &WorkspaceLedger,
    behind: &AccountBehind,
    txids: &[TxId],
    reason: Option<&str>,
    ctx: &AppContext,
) -> Result<(VenueCancel, LiveSync)> {
    ensure_recorded(mirror.state()?, txids, workspace)?;
    let sweep = cancel_each(
        &mut mirror,
        Heal::TxidFold,
        workspace.scope(),
        txids,
        reason,
        ctx,
    )
    .await?;
    if sweep.changed_nothing() {
        return Err(sweep.into_failure());
    }
    let fold = fold_sweep(&mut mirror, workspace.name().as_ref(), Heal::TxidFold, ctx).await;
    let cancel = sweep.into_receipt()?;
    let sync = LiveSync::new(workspace, fold, mirror.into_state()?, behind);
    Ok((cancel, sync))
}

fn ensure_recorded(state: &PaperState, txids: &[TxId], workspace: &WorkspaceLedger) -> Result<()> {
    let open = open_txids(state);
    match txids.iter().find(|txid| !open.contains(txid)) {
        Some(unknown) => Err(KrakenError::Validation(format!(
            "Order '{unknown}' is not an open order recorded by workspace '{}'. A workspace can \
             only cancel the orders it placed.",
            workspace.name()
        ))),
        None => Ok(()),
    }
}

/// Applies [`Heal::order_outcome`] to the venue verdicts. The cancellations
/// have already been sent, so a failed read warns and leaves the rows open.
async fn fold_sweep(
    mirror: &mut PaperAccount,
    scope: &str,
    heal: Heal,
    ctx: &AppContext,
) -> Reconciliation {
    match journal_mirror::reconcile_open_orders(mirror, heal, ctx).await {
        Ok(fold) => {
            if !fold.complete {
                tracing::warn!(
                    scope,
                    "venue verdict on open orders incomplete; unresolved orders remain in the \
                     mirror"
                );
            }
            fold
        }
        Err(err) => {
            tracing::warn!(
                scope,
                %err,
                "could not reconcile the ledger after the cancel request"
            );
            Reconciliation::unconfirmed()
        }
    }
}

/// One request per order: only Kraken's per-txid CancelOrder reply says which
/// orders closed (a batch reply is a bare count). Mirroring an unconfirmed
/// cancel would close a live order locally, and its retry would be refused.
async fn cancel_each(
    mirror: &mut PaperAccount,
    heal: Heal,
    decisions: &Path,
    txids: &[TxId],
    reason: Option<&str>,
    ctx: &AppContext,
) -> Result<CancelSweep> {
    // A missing key fails the command, not each order in turn.
    ctx.venues.ensure_signed_in(Credentials::Spot)?;
    let trade = ctx.venues.spot().trade();
    let mut sweep = CancelSweep::default();
    for txid in txids {
        match trade.cancel(OrderRef::Txid(txid.clone())).await {
            Ok(ack) => {
                sweep.totals.include(ack);
                if ack.confirms_exchange_order(txid) {
                    book_cancel(heal, mirror, txid);
                    if let Some(reason) = reason {
                        record_cancel_reason(decisions, txid.as_str(), reason);
                    }
                    sweep.cancelled.push(txid.clone());
                } else {
                    sweep.count_only = true;
                }
            }
            Err(err) => sweep.refused(heal, txid, err),
        }
    }
    Ok(sweep)
}

/// What the ledger books for a cancel the venue accepted.
fn book_cancel(heal: Heal, mirror: &mut PaperAccount, txid: &TxId) {
    match heal {
        Heal::TradeHistory => {
            if let Err(err) = journal_mirror::mirror_cancelled(mirror, txid) {
                tracing::warn!(
                    %txid,
                    %err,
                    "cancelled at the venue, but the mirror could not be read to record it"
                );
            }
        }
        // Folded from the venue's verdict once the sweep is sent.
        Heal::TxidFold => {}
    }
}

/// What the venue answered for each txid a sweep named.
#[derive(Default)]
struct CancelSweep {
    totals: CancelCount,
    count_only: bool,
    cancelled: Vec<TxId>,
    already_gone: Vec<TxId>,
    failed: Vec<CancelFailure>,
}

impl CancelSweep {
    fn refused(&mut self, heal: Heal, txid: &TxId, err: KrakenError) {
        // "No such order" ends a flatten only where ownership was checked; else
        // it is a typo. The row stays open: Kraken says this for any txid not
        // OPEN, a just-filled one included, and `QueryOrders` still folds it.
        let nothing_left = match heal {
            Heal::TxidFold => matches!(err, KrakenError::UnknownOrder(_)),
            Heal::TradeHistory => false,
        };
        if nothing_left {
            tracing::warn!(%txid, "the venue holds no such order; nothing to cancel");
            self.already_gone.push(txid.clone());
            return;
        }
        self.failed.push(CancelFailure {
            txid: txid.to_string(),
            verify_first: err.is_verify_first(),
            error: err.to_string(),
        });
    }

    /// Nothing cancelled and something failed: no order the sweep named can
    /// have changed at the venue.
    fn changed_nothing(&self) -> bool {
        self.totals.count == 0 && self.totals.pending != Some(true) && !self.failed.is_empty()
    }

    fn into_receipt(self) -> Result<VenueCancel> {
        if !self.failed.is_empty() {
            return Err(self.into_failure());
        }
        Ok(VenueCancel::Txids {
            totals: self.totals,
            has_count_only: self.count_only,
            cancelled: self.cancelled,
            already_gone: self.already_gone,
        })
    }

    fn into_failure(self) -> KrakenError {
        let ids = |txids: Vec<TxId>| txids.iter().map(ToString::to_string).collect();
        KrakenError::PartialCancel {
            totals: self.count_only.then_some(self.totals),
            cancelled: ids(self.cancelled),
            already_gone: ids(self.already_gone),
            failed: self.failed,
        }
    }
}

impl Execute for CancelBatch {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let batch = kraken_types::trade::CancelOrderBatchRequest::try_from(self)?;
        let cancelled = ctx.venues.spot().trade().cancel_batch(batch).await?;
        CommandOutput::field_table(&cancelled)
    }
}

impl Execute for CancelAll {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let ledger = ctx.ledger()?;
        match ledger {
            Ledger::Simulated(workspace) => {
                super::paper::cancel_all_on_workspace(ctx, workspace).await
            }
            Ledger::Allocation(workspace) => live_cancel_all(workspace, ctx).await,
            Ledger::Account(_) => master_cancel_all(ledger, ctx).await,
        }
    }

    /// Only the whole account is asked up front: a paper workspace simulates
    /// the sweep, and a live one asks once its sync has counted its orders.
    fn confirmation(&self, ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(match ctx.ledger()? {
            Ledger::Account(_) => Some(Confirmation::new("Cancel ALL open orders?")),
            Ledger::Simulated(_) | Ledger::Allocation(_) => None,
        })
    }
}

async fn live_cancel_all(workspace: &WorkspaceLedger, ctx: &AppContext) -> Result<CommandOutput> {
    // Reconcile before collecting the sweep: without it the mirror would still
    // list orders the venue already filled, and the sweep would count and
    // cancel orders that are gone.
    let Reconciled { account, fold } =
        journal_mirror::open_reconciled(ctx, workspace.journal()).await?;
    // Released before the prompt, which can wait on a person indefinitely.
    let state = account.into_state()?;
    let behind = journal_mirror::account_behind(ctx, workspace).await?;
    let open_ids = open_txids(&state);
    if open_ids.is_empty() {
        let mut out = CommandOutput::own_table(&AllOrdersCancelled::Venue(VenueCancel::Counted(
            CancelCount {
                count: 0,
                pending: None,
            },
        )))?;
        LiveSync::new(workspace, fold, state, &behind).stamp(&mut out);
        return Ok(out);
    }
    // The sync above tolerates a missing key; the prompt must not ask for a
    // cancel that cannot be sent.
    ctx.venues.ensure_signed_in(Credentials::Spot)?;
    ctx.confirm_destructive(&format!(
        "Cancel all {} open order(s) recorded by live workspace '{}'?",
        open_ids.len(),
        workspace.name(),
    ))?;
    let mirror = PaperAccount::open_at(workspace.journal(), ctx.origin())?;
    let (cancel, sync) =
        cancel_on_allocation(mirror, workspace, &behind, &open_ids, None, ctx).await?;
    let mut out = CommandOutput::own_table(&AllOrdersCancelled::Venue(cancel))?;
    sync.stamp(&mut out);
    Ok(out)
}

fn open_txids(state: &PaperState) -> Vec<TxId> {
    state
        .open_orders()
        .iter()
        .map(|order| TxId::from(&order.id))
        .collect()
}

/// The account-wide count cannot identify which mirrored orders closed or
/// filled.
async fn master_cancel_all(ledger: &Ledger, ctx: &AppContext) -> Result<CommandOutput> {
    let mut mirror = journal_mirror::open_mirror(ledger, ctx).await?;
    let has_orders = !mirror.state()?.open_orders().is_empty();
    let cancel = ctx.venues.spot().trade().cancel_all().await?;
    if has_orders && cancel.pending != Some(true) {
        fold_sweep(&mut mirror, "whole account", Heal::TradeHistory, ctx).await;
    }
    CommandOutput::own_table(&AllOrdersCancelled::Venue(cancel.into()))
}

impl Execute for CancelAfter {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Self { timeout } = self;
        let switch = ctx
            .venues
            .spot()
            .trade()
            .cancel_all_orders_after(timeout)
            .await?;
        CommandOutput::field_table(&switch)
    }
}

/// A rationale for a live cancel, which names an order but no pair.
/// Best-effort: the cancel is already real.
fn record_cancel_reason(scope: &Path, order_id: &str, reason: &str) {
    let appended = super::paper::reason_target(scope)
        .and_then(|log| super::paper::log_cancel_at(&log, None, order_id, reason));
    if let Err(err) = appended {
        tracing::warn!(order_id, %err, "order cancelled but decision-log append failed");
    }
}

/// A rationale for a live order. Best-effort like the paper path: the order is
/// already real.
fn record_order_reason(scope: &Path, side: OrderSide, pair: &str, txid: &str, reason: &str) {
    let appended = super::paper::reason_target(scope)
        .and_then(|log| super::paper::log_decision_at(&log, side, pair, txid, reason));
    if let Err(err) = appended {
        tracing::warn!(txid, %err, "live order placed but decision-log append failed");
    }
}

/// The mode switch: one order vocabulary, the backend picked
/// by the workspace the guard resolved. This boundary keeps named live
/// workspaces from falling through to the real account.
async fn route_order(placement: Placement, ctx: &AppContext) -> Result<CommandOutput> {
    let (order, asset_class) = (placement.order.clone(), placement.asset_class);
    let ledger = ctx.ledger()?;
    let routed = match ledger {
        Ledger::Simulated(workspace) => paper_order(placement, workspace, ctx).await,
        Ledger::Account(_) => master_order(placement, ledger, ctx).await,
        Ledger::Allocation(workspace) => live_order(placement, workspace, ctx).await,
    };
    // Each route has released the order's lock by now.
    match routed {
        Err(err) => Err(with_rejection_facts(ctx, err, &order, asset_class).await),
        placed => placed,
    }
}

async fn live_order(
    placement: Placement,
    workspace: &WorkspaceLedger,
    ctx: &AppContext,
) -> Result<CommandOutput> {
    let manifest = workspace.manifest();
    ensure_paper_mappable(&placement, manifest)?;
    let request = placement.request();
    let limit = kraken_workspace::policy::ledger_price(manifest.mode, request.price)?;
    let pair: VenuePair = request.pair.parse()?;
    kraken_workspace::policy::ensure_pair_allowed(manifest, pair.symbol().as_str())?;
    let order = LedgerOrder {
        side: request.side,
        pair,
        volume: request.volume,
        limit,
    };
    // Level the ledger and check the allocation BEFORE the venue call: an
    // over-allocated workspace would otherwise record real orders against
    // money the account no longer holds.
    let sync = journal_mirror::sync_live_workspace(ctx, workspace).await?;
    let gate = sync.allocation();
    let order = match gate.screen(order)? {
        Screened::Priced(order) => order,
        // Priced before the journal opens: the ask fetch is a venue round-trip
        // and the lock below should span only the check and the order.
        Screened::AtMarket(order) => {
            let ask = market_ask(ctx, order.pair()).await;
            order.at(ask)?
        }
    };
    // Open the mirror BEFORE the funds check: its writer lock serializes
    // concurrent trades, so the ledger checked here is the ledger this order
    // lands on — two parallel orders cannot both pass against one snapshot.
    // A validate-only request places nothing, so no mirror and no race.
    let mut mirror = if request.validate {
        None
    } else {
        Some(PaperAccount::open_at(workspace.journal(), ctx.origin())?)
    };
    let ledger = match &mirror {
        Some(mirror) => mirror.state()?,
        None => sync.ledger(),
    };
    let admitted = gate.admit(&order, ledger)?;
    // A pending market order reserves its spend until the fill folds: with a
    // zero reservation, every order until reconciliation would pass the funds
    // check against money already committed.
    let mut out = master_order_on(
        mirror.as_mut(),
        workspace.scope(),
        placement,
        admitted.valuation(),
        ctx,
    )
    .await?;
    // The receipt's spendable figure must carry the order it reports: the
    // sync's snapshot predates the reservation just booked. Best-effort like
    // the mirror itself — the order is already real, so an unreadable mirror
    // falls back to the sync's figure rather than failing the receipt.
    let ledger = match &mirror {
        Some(mirror) => mirror.state(),
        None => Ok(sync.ledger()),
    };
    match ledger {
        Ok(ledger) => sync.stamp_with_spendable(&mut out, gate.spendable(ledger)),
        Err(err) => {
            tracing::warn!(%err, "receipt stamped with the pre-order spendable figure");
            sync.stamp(&mut out);
        }
    }
    Ok(out)
}

async fn market_ask(ctx: &AppContext, pair: &VenuePair) -> Result<Decimal> {
    Ok(ctx.venues.spot().market().quote(pair).await?.ask)
}

/// The explicit paper mapping: market/limit, price, --validate, and
/// --reason cross 1:1; any other set flag is refused naming the parameter —
/// honest validation, never silent degradation.
fn ensure_paper_mappable(
    placement: &Placement,
    manifest: &kraken_workspace::WorkspaceManifest,
) -> Result<()> {
    // Exhaustive: a request field added here must be mapped or refused.
    let kraken_types::trade::OrderRequest {
        side: _,
        pair: _,
        volume: _,
        order_type,
        price: _,
        price2,
        leverage,
        oflags,
        reduce_only,
        stp_type,
        trigger,
        time_in_force,
        display_vol,
        start_time,
        expire_time,
        deadline,
        userref,
        cl_ord_id,
        conditional_close,
        validate: _,
    } = placement.request();
    // Keyed by the clap ids of `order buy`'s arguments, which name the flags.
    let unsupported: &[(&str, bool)] = &[
        ("price2", price2.is_some()),
        ("displayvol", display_vol.is_some()),
        ("trigger", trigger.is_some()),
        ("leverage", leverage.is_some()),
        ("reduce_only", *reduce_only == Some(true)),
        ("timeinforce", time_in_force.is_some()),
        ("start_time", start_time.is_some()),
        ("expire_time", expire_time.is_some()),
        ("userref", userref.is_some()),
        ("cl_ord_id", cl_ord_id.is_some()),
        ("oflags", !oflags.is_empty()),
        ("stptype", stp_type.is_some()),
        ("close_ordertype", conditional_close.is_some()),
        ("deadline", deadline.is_some()),
        // Paper prices from the unscoped pair catalog, so only a class that
        // scopes the request is one it cannot honour.
        (
            "asset_class",
            placement
                .asset_class
                .and_then(crate::venue::pair_class)
                .is_some(),
        ),
    ];
    let flag = long_flag::<OrderRequest>;
    if let Some((id, _)) = unsupported.iter().find(|(_, set)| *set) {
        return Err(manifest.unsupported(format!("order {}", flag(id))).into());
    }
    if !matches!(order_type, Type::Market | Type::Limit) {
        return Err(manifest
            .unsupported(format!("order {} {order_type}", flag("type")))
            .into());
    }
    Ok(())
}

async fn paper_order(
    mut placement: Placement,
    workspace: &WorkspaceLedger,
    ctx: &AppContext,
) -> Result<CommandOutput> {
    let manifest = workspace.manifest();
    ensure_paper_mappable(&placement, manifest)?;
    let cost = placement.cost.take();
    let request = placement.request();
    let order_type = request.order_type.to_string();
    let routed = super::paper::RoutedOrder {
        side: request.side,
        pair: &request.pair,
        volume: request.volume,
        order_type: &order_type,
        price: kraken_workspace::policy::ledger_price(manifest.mode, request.price)?,
        reason: placement.reason.as_deref(),
    };
    if !request.validate {
        return super::paper::place_routed_order(ctx, workspace, routed, cost).await;
    }
    super::paper::validate_routed_order(ctx, workspace, routed).await?;
    CommandOutput::own_table(&OrderReceipt {
        core: ReceiptCore::requested(TradeMode::Paper, ReceiptStatus::Validated, None, request),
        venue: None,
        paper: None,
        cost: cost.map(CostOutcome::Estimated),
    })
}

async fn master_order(
    placement: Placement,
    ledger: &Ledger,
    ctx: &AppContext,
) -> Result<CommandOutput> {
    // A validate-only request places nothing, so no mirror.
    let mut mirror = if placement.request().validate {
        None
    } else {
        Some(journal_mirror::open_mirror(ledger, ctx).await?)
    };
    // No allocation gate on the whole-account path, so a market order stays
    // unvalued and books no reservation; a relative price is Kraken's to
    // resolve, so it books none either.
    let valuation = placement.request().price.and_then(Price::absolute);
    let mut out =
        master_order_on(mirror.as_mut(), ledger.scope(), placement, valuation, ctx).await?;
    // Name the scope rather than letting its absence imply it: a live workspace
    // adds `Scope: … allocation …` here, so an unlabelled table would leave the
    // widest-reaching order in the CLI as the one that says least about itself.
    out.stamp_context_row("Scope", "the WHOLE real account, no workspace limit");
    Ok(out)
}

/// Takes an already-opened mirror so the live path's funds check, submission
/// and receipt share one lock window. The mirror reserves the order at
/// `valuation`.
async fn master_order_on(
    mirror: Option<&mut PaperAccount>,
    decision_scope: &Path,
    placement: Placement,
    valuation: Option<Decimal>,
    ctx: &AppContext,
) -> Result<CommandOutput> {
    let Placement {
        order,
        cost,
        asset_class,
        reason,
    } = placement;
    let placed = ctx.venues.spot().trade().order(&order, asset_class).await?;

    let request = order.request();
    if let (Some(mirror), Some(txid)) = (mirror, placed.txid.as_ref()) {
        journal_mirror::mirror_submitted(mirror, txid, request, valuation);
        if let Some(reason) = reason.as_deref() {
            record_order_reason(
                decision_scope,
                request.side,
                &request.pair,
                txid.as_str(),
                reason,
            );
        }
    }
    let status = if request.validate {
        ReceiptStatus::Validated
    } else {
        ReceiptStatus::Submitted
    };
    let cost = if let Some(cost) = cost {
        Some(CostOutcome::Estimated(cost))
    } else if request.validate {
        validated_cost(ctx, &order, asset_class).await
    } else {
        None
    };
    CommandOutput::own_table(&OrderReceipt {
        core: ReceiptCore::requested(
            TradeMode::Live,
            status,
            placed.txid.as_ref().map(ToString::to_string),
            request,
        ),
        venue: Some(published_json(&placed.reply)?),
        paper: None,
        cost,
    })
}

/// A refusal whose code names facts the caller fixes the order with gets
/// them: the pair's limits, or the margin shortfall. A failed read keeps the
/// code without them.
async fn with_rejection_facts(
    ctx: &AppContext,
    mut err: KrakenError,
    order: &ValidOrder,
    asset_class: Option<AssetClass>,
) -> KrakenError {
    let request = order.request();
    if let KrakenError::Coded { rejection, .. } = &mut err {
        match rejection {
            Rejection::OrderBelowMinimum { pair, limits } => {
                *pair = Some(request.pair.clone());
                *limits = fact_if_read(
                    ctx.venues
                        .spot()
                        .market()
                        .pair_limits(&request.pair, asset_class)
                        .await,
                    "pair limits",
                );
            }
            Rejection::InsufficientMargin { shortfall } => {
                *shortfall = fact_if_read(margin_shortfall(ctx, order).await, "margin shortfall");
            }
            _ => {}
        }
    }
    err
}

fn fact_if_read<T>(read: Result<Option<T>>, fact: &'static str) -> Option<T> {
    read.unwrap_or_else(|err| {
        tracing::warn!(error = %err, fact, "a refused order keeps its code without this fact");
        None
    })
}

/// `None` for a cash order, and for one whose fill price or base volume is
/// not known.
async fn margin_shortfall(ctx: &AppContext, order: &ValidOrder) -> Result<Option<MarginShortfall>> {
    let request = order.request();
    let (Some(leverage), Some(fill)) = (request.leverage, order.fill_price()) else {
        return Ok(None);
    };
    // A volume in the quote currency, or the 0 that closes a margin position,
    // has no base volume to price.
    if request.oflags.contains(&OFlag::Viqc) || request.volume.is_zero() {
        return Ok(None);
    }
    let pair: VenuePair = request.pair.parse()?;
    let price = match fill {
        FillPrice::Touch => ctx
            .venues
            .spot()
            .market()
            .top_of_book(pair.venue())
            .await?
            .touch(request.side),
        FillPrice::Limit(limit) => limit,
    };
    let Some(cost) = request.volume.checked_mul(price) else {
        tracing::warn!(pair = %request.pair, "the order cost overflows, so the margin facts are left out");
        return Ok(None);
    };
    let asset = Symbol::from(pair).quote().to_owned();
    let available = ctx.venues.spot().account().free_margin(&asset).await?;
    Ok(MarginShortfall::new(cost, leverage, available, asset))
}

/// Kraken's validate reply has no fee, so the CLI prices the order itself. A
/// failed read keeps Kraken's verdict and names the read's error category.
async fn validated_cost(
    ctx: &AppContext,
    order: &ValidOrder,
    asset_class: Option<AssetClass>,
) -> Option<CostOutcome> {
    let cost = cost_request(order, asset_class)?;
    let read = ctx
        .venues
        .spot()
        .account()
        .order_cost(order.request().pair.clone(), cost)
        .await;
    Some(match read {
        Ok(cost) => CostOutcome::Estimated(cost),
        Err(err) => {
            tracing::warn!(error = %err, "order validated, but its cost could not be read");
            CostOutcome::Unavailable(err.category())
        }
    })
}

/// The orders an estimate covers: spot market, and spot limit at an absolute
/// price, sized in the base asset. A margin order debits no notional, so a
/// cash total would mislead; the estimate reads the spot book and spot rates,
/// so a forex order gets none.
fn cost_request(order: &ValidOrder, asset_class: Option<AssetClass>) -> Option<CostRequest> {
    let request = order.request();
    if request.oflags.contains(&OFlag::Viqc)
        || request.leverage.is_some()
        || asset_class == Some(AssetClass::Forex)
    {
        return None;
    }
    let limit = match order.fill_price()? {
        FillPrice::Touch => None,
        FillPrice::Limit(limit) => Some(limit),
    };
    let fee_in = if request.oflags.contains(&OFlag::Fcib) {
        FeePreference::Base
    } else {
        FeePreference::Quote
    };
    let execution = if request.oflags.contains(&OFlag::Post) {
        Execution::PostOnly
    } else if matches!(
        request.time_in_force,
        Some(TimeInForce::Ioc | TimeInForce::Fok)
    ) {
        Execution::Immediate
    } else {
        Execution::Any
    };
    Some(CostRequest {
        side: request.side,
        volume: request.volume,
        limit,
        fee_in,
        execution,
    })
}

/// A batch file: Kraken's AddOrderBatch order objects, without a pair.
fn batch_entries(contents: &JsonInput) -> Result<Vec<BatchOrderEntry>> {
    contents.decode().map_err(|e| {
        KrakenError::Validation(format!(
            "Batch file must contain a JSON array of orders in Kraken's AddOrderBatch fields, \
             without `pair` (--pair names it once for the batch): {e}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::limit_order_args as order;

    /// The command the arguments make, converted the way `execute` converts it.
    fn placed(side: OrderSide, order: OrderRequest) -> Placement {
        let request = order.sized(side, "0.01".parse().unwrap()).unwrap();
        Placement::new(request, order).unwrap()
    }

    /// Only a cash market order, or a limit at an absolute price, gets an
    /// estimate.
    #[test]
    fn only_a_cash_order_at_one_known_price_is_estimated() {
        use kraken_types::trade::{OrderRequest as Request, PriceUnit};
        use rust_decimal_macros::dec;
        let market = || Request::new("BTC/USD", dec!(1), OrderSide::Buy);
        let cost_request =
            |request: Request, class| cost_request(&ValidOrder::try_from(request).unwrap(), class);
        let limit = || market().order_type(Type::Limit).price(dec!(60000));
        let relative = Price::Offset {
            unit: PriceUnit::Percent,
            value: dec!(-1),
        };
        for unpriced in [
            market().leverage(2),
            market().oflags(vec![OFlag::Viqc]),
            market().order_type(Type::StopLoss).price(dec!(55000)),
            limit().price(relative),
        ] {
            assert_eq!(cost_request(unpriced.clone(), None), None, "{unpriced:?}");
        }
        assert_eq!(cost_request(market(), Some(AssetClass::Forex)), None);
        assert!(cost_request(market(), Some(AssetClass::TokenizedAsset)).is_some());
        let execution = |request: Request| cost_request(request, None).map(|cost| cost.execution);
        assert_eq!(
            execution(limit().oflags(vec![OFlag::Post])),
            Some(Execution::PostOnly)
        );
        assert_eq!(
            execution(limit().time_in_force(TimeInForce::Ioc)),
            Some(Execution::Immediate)
        );
        assert_eq!(
            cost_request(market().oflags(vec![OFlag::Fcib]), None).map(|cost| cost.fee_in),
            Some(FeePreference::Base)
        );
    }

    /// A workspace refuses each venue-only order flag naming it as typed.
    #[test]
    fn an_unmappable_order_flag_is_refused_by_its_name() {
        use crate::commands::test_support::parse;
        use kraken_contract::command::Command;
        let manifest = crate::commands::test_support::paper_manifest();
        let cases: &[(&[&str], &str)] = &[
            (
                &["--type", "stop-loss-limit", "--price2", "49000"],
                "order --price2",
            ),
            (
                &["--type", "iceberg", "--displayvol", "0.001"],
                "order --displayvol",
            ),
            (
                &["--type", "stop-loss", "--trigger", "index"],
                "order --trigger",
            ),
            (&["--leverage", "2"], "order --leverage"),
            (&["--timeinforce", "IOC"], "order --timeinforce"),
            (&["--start-time", "+5"], "order --start-time"),
            (&["--expire-time", "+60"], "order --expire-time"),
            (&["--userref", "7"], "order --userref"),
            (&["--cl-ord-id", "grid-1"], "order --cl-ord-id"),
            (&["--oflags", "post"], "order --oflags"),
            (&["--stptype", "cancel-newest"], "order --stptype"),
            (
                &["--close-ordertype", "limit", "--close-price", "60000"],
                "order --close-ordertype",
            ),
            (&["--deadline", "2030-01-01T00:00:00Z"], "order --deadline"),
            (&["--asset-class", "tokenized_asset"], "order --asset-class"),
            (&["--type", "stop-loss"], "order --type stop-loss"),
        ];
        for (flags, what) in cases {
            let argv = [
                &["order", "buy", "XBTUSD", "0.01", "--price", "50000"],
                *flags,
            ]
            .concat();
            let Command::Order(OrderCommand::Buy(buy)) = parse(&argv) else {
                panic!("{argv:?} is an order buy");
            };
            let refused = ensure_paper_mappable(&placed(OrderSide::Buy, buy.order), &manifest)
                .unwrap_err()
                .to_string();
            assert!(
                refused.contains(&format!(": {what} has no paper equivalent")),
                "{refused}"
            );
        }
    }

    /// Live reads the pair's limits with no class for `--asset-class currency`,
    /// so paper takes it too: currency is the class paper prices.
    #[test]
    fn a_paper_order_accepts_the_currency_class() {
        use crate::commands::test_support::parse;
        use kraken_contract::command::Command;
        let Command::Order(OrderCommand::Buy(buy)) = parse(&[
            "order",
            "buy",
            "XBTUSD",
            "0.01",
            "--price",
            "50000",
            "--asset-class",
            "currency",
        ]) else {
            panic!("an order buy");
        };
        let manifest = crate::commands::test_support::paper_manifest();
        ensure_paper_mappable(&placed(OrderSide::Buy, buy.order), &manifest).unwrap();
    }

    /// A batch file the way `order batch` reads and checks it.
    fn batch(file: &str) -> Result<AddOrderBatchRequest> {
        let batch = AddOrderBatchRequest::new("XBTUSD", batch_entries(&JsonInput::file(file))?);
        batch.validate()?;
        Ok(batch)
    }

    fn batch_refusal(file: &str) -> String {
        batch(file).unwrap_err().to_string()
    }

    #[test]
    fn batch_rejects_non_array() {
        assert!(batch_refusal(r#"{"not": "an array"}"#).contains("JSON array"));
    }

    #[test]
    fn a_batch_entry_with_a_minus_trailing_offset_keeps_its_code() {
        let file = r#"[{"ordertype":"limit","type":"buy","volume":"0.01","price":"50000"},
                       {"ordertype":"trailing-stop","type":"sell","volume":"0.01","price":"-5%"}]"#;
        let envelope = batch(file).unwrap_err().to_json_envelope();
        assert_eq!(envelope["code"], "trailing_offset_sign");
    }

    /// Regression: the ETHUSD sell went out on the XBTUSD batch.
    #[test]
    fn a_batch_order_naming_a_pair_is_refused() {
        let file = r#"[{"ordertype":"limit","type":"buy","volume":"0.01","price":"50000"},
                       {"pair":"ETHUSD","ordertype":"limit","type":"sell","volume":"1","price":"5000"}]"#;
        let refused = batch_refusal(file);
        assert!(refused.contains("unknown field `pair`"), "{refused}");
        assert!(refused.contains("--pair names it once"), "{refused}");
    }

    /// Regression: every batch reached Kraken in a shape it refused.
    #[tokio::test]
    async fn a_cancel_batch_reaches_kraken_as_bare_ids() {
        use crate::commands::test_support::{mount_private, parse, venue_ctx};
        use kraken_contract::command::Command;
        let server = wiremock::MockServer::start().await;
        mount_private(&server, "CancelOrderBatch").await;
        let argv = [
            "order",
            "cancel-batch",
            "OAAA-1,-7",
            "-42",
            "OAAA-1",
            "--cl-ord-ids",
            "grid.1",
        ];
        let Command::Order(OrderCommand::CancelBatch(args)) = parse(&argv) else {
            panic!("fixture is a cancel-batch");
        };
        let out = args
            .execute(&venue_ctx(server.uri(), "test-api-key"))
            .await
            .unwrap();
        assert_eq!(out.data["count"], 2);

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["orders"], serde_json::json!(["OAAA-1", -7, -42]));
        assert_eq!(body["cl_ord_ids"], serde_json::json!(["grid.1"]));
    }

    /// A validate Kraken refuses with `kraken_error`, each request in `facts`
    /// answering its reply; it opens no mirror log, so these tests run side by
    /// side.
    async fn refused_order(
        argv: &[&str],
        kraken_error: &str,
        facts: Vec<(wiremock::MockBuilder, serde_json::Value)>,
    ) -> serde_json::Value {
        use crate::commands::test_support::{parse, venue_ctx};
        use wiremock::{Mock, ResponseTemplate, matchers::path};
        let server = wiremock::MockServer::start().await;
        Mock::given(path("/0/private/AddOrder"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "error": [kraken_error] })),
            )
            .mount(&server)
            .await;
        for (request, reply) in facts {
            request
                .respond_with(ResponseTemplate::new(200).set_body_json(reply))
                .mount(&server)
                .await;
        }
        crate::commands::execute_command(&venue_ctx(server.uri(), "test-api-key"), parse(argv))
            .await
            .unwrap_err()
            .to_json_envelope()
    }

    async fn order_under_the_minimum(pairs: serde_json::Value) -> serde_json::Value {
        use wiremock::{
            Mock,
            matchers::{path, query_param},
        };
        let argv = [
            "order",
            "buy",
            "BTCUSD",
            "0.00001",
            "--type",
            "limit",
            "--price",
            "60000",
            "--validate",
        ];
        refused_order(
            &argv,
            "EGeneral:Invalid arguments:volume minimum not met",
            // Unfiltered, AssetPairs lists every pair, and the first would pose
            // as BTCUSD's limits.
            vec![(
                Mock::given(path("/0/public/AssetPairs")).and(query_param("pair", "BTCUSD")),
                pairs,
            )],
        )
        .await
    }

    /// Released 0.5 sent a `-5%` trailing offset to Kraken, which answered
    /// only "Invalid price".
    #[tokio::test]
    async fn a_trailing_offset_without_plus_is_refused_with_a_code_before_sending() {
        use crate::commands::test_support::{parse, venue_ctx};
        let server = wiremock::MockServer::start().await;
        let ctx = venue_ctx(server.uri(), "test-api-key");
        let argv = [
            "order",
            "sell",
            "BTCUSD",
            "0.0001",
            "--type",
            "trailing-stop",
            "--price=-5%",
            "--validate",
        ];
        let envelope = crate::commands::execute_command(&ctx, parse(&argv))
            .await
            .unwrap_err()
            .to_json_envelope();
        assert_eq!(envelope["error"], "validation");
        assert_eq!(envelope["code"], "trailing_offset_sign");
        let message = envelope["message"].as_str().unwrap();
        assert!(message.starts_with("Validation error: "), "{message}");
        assert!(message.contains("+5%"), "{message}");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// A 2x margin buy refused for exceeding the account's free margin.
    /// The `TradeBalance` fixture returns `balance`.
    async fn margin_order_refused(balance: serde_json::Value) -> serde_json::Value {
        use wiremock::{
            Mock,
            matchers::{body_string_contains, path},
        };
        let argv = [
            "order",
            "buy",
            "BTCUSD",
            "50",
            "--type",
            "limit",
            "--price",
            "60000",
            "--leverage",
            "2",
            "--validate",
        ];
        refused_order(
            &argv,
            "EOrder:Insufficient initial margin",
            vec![(
                // Kraken states the balance in USD unless the asset is sent.
                Mock::given(path("/0/private/TradeBalance"))
                    .and(body_string_contains(r#""asset":"USD""#)),
                balance,
            )],
        )
        .await
    }

    #[tokio::test]
    async fn an_account_margin_shortfall_names_required_and_available() {
        use crate::commands::test_support::fixture;
        let envelope = margin_order_refused(fixture("TradeBalance.json")).await;
        assert_eq!(envelope["code"], "insufficient_margin", "{envelope}");
        // 50 × 60000 at 2x; the fixture has no `mfo`, so `mf` stands in.
        assert_eq!(envelope["required"], "1500000");
        assert_eq!(envelope["available"], "375.1678");
        assert_eq!(envelope["asset"], "USD");
    }

    #[tokio::test]
    async fn a_market_margin_sell_needs_its_margin_at_the_bid() {
        use crate::commands::test_support::fixture;
        use wiremock::{Mock, matchers::path};
        let argv = [
            "order",
            "sell",
            "BTCUSD",
            "50",
            "--type",
            "market",
            "--leverage",
            "2",
            "--validate",
        ];
        let envelope = refused_order(
            &argv,
            "EOrder:Insufficient initial margin",
            vec![
                (
                    Mock::given(path("/0/public/Ticker")),
                    fixture("Ticker-fee-key.json"),
                ),
                (
                    Mock::given(path("/0/private/TradeBalance")),
                    fixture("TradeBalance.json"),
                ),
            ],
        )
        .await;
        // 50 × the 63203.5 bid at 2x.
        assert_eq!(envelope["required"], "1580087.5", "{envelope}");
    }

    #[tokio::test]
    async fn kraken_s_free_margin_for_orders_wins_over_its_free_margin() {
        use crate::commands::test_support::fixture;
        let mut balance = fixture("TradeBalance.json");
        balance["result"]["mfo"] = "300.25".into();
        let envelope = margin_order_refused(balance).await;
        assert_eq!(envelope["available"], "300.25", "{envelope}");
    }

    /// Bob !196: `required` is stated in the pair's quote asset, so the
    /// balance has to be read in it, not in Kraken's default USD.
    #[tokio::test]
    async fn the_margin_balance_is_read_in_the_pairs_quote_asset() {
        use crate::commands::test_support::fixture;
        use wiremock::{
            Mock,
            matchers::{body_string_contains, path},
        };
        let argv = [
            "order",
            "buy",
            "BTCEUR",
            "1",
            "--type",
            "limit",
            "--price",
            "50000",
            "--leverage",
            "2",
            "--validate",
        ];
        let envelope = refused_order(
            &argv,
            "EOrder:Insufficient initial margin",
            vec![(
                Mock::given(path("/0/private/TradeBalance"))
                    .and(body_string_contains(r#""asset":"EUR""#)),
                fixture("TradeBalance.json"),
            )],
        )
        .await;
        assert_eq!(envelope["asset"], "EUR", "{envelope}");
        // 1 × 50000 at 2x, with `mf` standing in for the missing `mfo`.
        assert_eq!(envelope["required"], "25000");
        assert_eq!(envelope["available"], "375.1678");
    }

    /// Bob !196: volume 0 closes a margin position, so the CLI cannot say what
    /// the order costs.
    #[tokio::test]
    async fn a_margin_close_with_volume_zero_gets_the_code_without_amounts() {
        use crate::commands::test_support::fixture;
        use wiremock::{Mock, matchers::path};
        let argv = [
            "order",
            "sell",
            "BTCUSD",
            "0",
            "--type",
            "limit",
            "--price",
            "60000",
            "--leverage",
            "2",
            "--validate",
        ];
        let envelope = refused_order(
            &argv,
            "EOrder:Margin level too low",
            vec![(
                Mock::given(path("/0/private/TradeBalance")),
                fixture("TradeBalance.json"),
            )],
        )
        .await;
        assert_eq!(envelope["code"], "insufficient_margin", "{envelope}");
        assert_eq!(envelope.get("required"), None, "{envelope}");
        assert_eq!(envelope.get("available"), None, "{envelope}");
    }

    #[tokio::test]
    async fn an_unread_trade_balance_leaves_the_margin_code_alone() {
        let envelope =
            margin_order_refused(serde_json::json!({ "error": ["EGeneral:Internal error"] })).await;
        assert_eq!(envelope["code"], "insufficient_margin", "{envelope}");
        assert_eq!(envelope.get("required"), None);
    }

    #[tokio::test]
    async fn an_order_under_the_minimum_names_the_pair_limits() {
        use crate::commands::test_support::fixture;
        let entry = fixture("AssetPairs-fee-keys.json")["result"]["XXBTZUSD"].clone();
        let pairs = serde_json::json!({ "error": [], "result": { "XXBTZUSD": entry } });
        let envelope = order_under_the_minimum(pairs).await;
        assert_eq!(envelope["error"], "api", "{envelope}");
        assert_eq!(envelope["code"], "order_below_minimum");
        assert_eq!(envelope["pair"], "BTCUSD");
        assert_eq!(envelope["ordermin"], "0.00006");
        assert_eq!(envelope["costmin"], "0.5");
        assert_eq!(envelope["lot_decimals"], 8);
    }

    #[tokio::test]
    async fn unread_pair_limits_leave_the_code_alone() {
        let pairs = serde_json::json!({ "error": ["EGeneral:Internal error"] });
        let envelope = order_under_the_minimum(pairs).await;
        assert_eq!(envelope["code"], "order_below_minimum", "{envelope}");
        assert_eq!(envelope["pair"], "BTCUSD");
        assert_eq!(envelope.get("ordermin"), None);
    }

    /// Kraken's validate reply has no fee, so the receipt carries the CLI's
    /// estimate, priced from the account's rates and the live book.
    #[tokio::test]
    async fn a_live_validate_prices_the_order() {
        use crate::commands::test_support::{fixture, mount_private, parse, venue_ctx};
        use wiremock::{Mock, ResponseTemplate, matchers::path};
        let server = wiremock::MockServer::start().await;
        mount_private(&server, "AddOrder").await;
        for (route, file) in [
            ("/0/private/TradeVolume", "TradeVolume-schedules.json"),
            ("/0/public/Ticker", "Ticker-fee-key.json"),
            ("/0/public/Assets", "Assets-ZUSD.json"),
            ("/0/public/AssetPairs", "AssetPairs-fee-keys.json"),
        ] {
            Mock::given(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(fixture(file)))
                .mount(&server)
                .await;
        }
        let argv = [
            "order",
            "buy",
            "BTCUSD",
            "0.001",
            "--type",
            "limit",
            "--price",
            "60000",
            "--validate",
        ];
        let out = crate::commands::execute_command(
            &venue_ctx(server.uri(), "test-api-key"),
            parse(&argv),
        )
        .await
        .unwrap();
        assert_eq!(out.data["status"], "validated");
        assert_eq!(out.data["cost"]["fee_if_taker"], "0.1200");
        assert_eq!(out.data["cost"]["total_if_taker"], "60.1200");
        assert!(out.data.get("cost_unavailable").is_none());
        let placed = server.received_requests().await.unwrap();
        let add_order = placed
            .iter()
            .find(|request| request.url.path() == "/0/private/AddOrder")
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&add_order.body).unwrap();
        assert_eq!(body["validate"], true);
    }

    /// Pins venue truth flowing through [`master_order`] and [`master_cancel`]
    /// into the receipt envelope and the mirror journal against a mock venue.
    mod mirror_wiring {
        use super::{
            super::{CancelTarget, master_cancel, master_order},
            order, placed,
        };
        pub(super) use crate::commands::test_support::venue_ctx;
        use crate::commands::{
            Execute as _,
            test_support::{admitted_at, mount_balance, parse},
        };
        use kraken_core::OrderSide;
        use kraken_workspace::Ledger;
        use serde_json::json;
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };

        /// The real account's ledger at `root`, as admission resolves it.
        fn account_at(root: &std::path::Path) -> Ledger {
            Ledger::resolve(root, None).unwrap()
        }

        #[tokio::test]
        async fn master_order_mirrors_the_venue_txid_and_returns_a_live_receipt() {
            let server = MockServer::start().await;
            mount_balance(&server, "1000.00").await;
            Mock::given(method("POST"))
                .and(path("/0/private/AddOrder"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "descr": { "order": "buy 0.01000000 XBTUSD @ limit 50000.0" },
                        "txid": ["OTEST1-MIRROR-00001"]
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;

            let dir = tempfile::tempdir().unwrap();
            let account = account_at(dir.path());
            let journal = account.journal();
            let ctx = venue_ctx(server.uri(), "test-api-key");
            let out = master_order(placed(OrderSide::Buy, order()), &account, &ctx)
                .await
                .unwrap();

            // The unified envelope: identity in the core, venue verbatim.
            assert_eq!(out.data["mode"], "live");
            assert_eq!(out.data["status"], "submitted");
            assert_eq!(out.data["order_id"], "OTEST1-MIRROR-00001");
            assert_eq!(out.data["venue"]["txid"][0], "OTEST1-MIRROR-00001");

            let events: Vec<serde_json::Value> = std::fs::read_to_string(&journal)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(events[0]["event"], "attached", "anchor precedes the order");
            let submitted = events
                .iter()
                .find(|e| e["event"] == "order_submitted")
                .expect("venue order mirrored");
            assert_eq!(submitted["order"]["id"], "OTEST1-MIRROR-00001");
            // The workspace's own commitment, so `balance` reports what is left
            // to spend: 0.01 × 50000 of the funding asset. Kraken's separate
            // hold against the account is not this figure and is not knowable
            // here — recording zero read as "nothing is committed".
            assert_eq!(submitted["order"]["reserved_amount"], "500.00");
            assert_eq!(submitted["order"]["reserved_asset"], "USD");
        }

        /// Without a workspace there is no ownership check, so an unrecognised
        /// transaction ID is a typo and must keep failing rather than report a
        /// successful flatten.
        #[tokio::test]
        async fn an_unknown_order_still_fails_the_sweep_without_a_workspace() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/0/private/CancelOrder"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": ["EOrder:Unknown order"], "result": null
                })))
                .mount(&server)
                .await;

            let dir = tempfile::tempdir().unwrap();
            let ctx = venue_ctx(server.uri(), "shared-account-key");
            let target = CancelTarget::Txids(
                kraken_types::trade::TxIds::try_from(vec!["OTYPO-00000-XXXXXX".to_owned()])
                    .unwrap(),
            );
            let err = master_cancel(target, None, &account_at(dir.path()), &ctx)
                .await
                .expect_err("a typo must not read as a completed flatten");

            assert!(err.to_string().contains("1 failed"), "{err}");
        }

        /// Regression: `--cl-ord-id` returned before the decision log, so the
        /// `--reason` the contract promises to record was dropped.
        #[tokio::test]
        async fn a_client_order_id_cancel_records_its_reason_only_when_confirmed() {
            for (ack, confirmed) in [
                (json!({"count": 1}), true),
                (json!({"count": 0}), false),
                (json!({"count": 1, "pending": true}), false),
            ] {
                let server = MockServer::start().await;
                mount_balance(&server, "1000").await;
                Mock::given(method("POST"))
                    .and(path("/0/private/CancelOrder"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "error": [], "result": ack
                    })))
                    .expect(1)
                    .mount(&server)
                    .await;
                let root = tempfile::tempdir().unwrap();
                let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);

                let out = parse(&[
                    "order",
                    "cancel",
                    "--cl-ord-id",
                    "grid-1",
                    "--reason",
                    "flatten before the print",
                ])
                .execute(&ctx)
                .await
                .unwrap();

                let mut expected = ack;
                expected["mode"] = json!("live");
                assert_eq!(out.data, expected);
                let decisions = root.path().join(kraken_workspace::DECISIONS_FILE);
                if !confirmed {
                    assert!(
                        !decisions.exists()
                            || std::fs::read_to_string(&decisions).unwrap().is_empty()
                    );
                    continue;
                }
                let log = std::fs::read_to_string(decisions)
                    .expect("the reason reached the decision log");
                let decision: serde_json::Value =
                    serde_json::from_str(log.lines().next().unwrap()).unwrap();
                assert_eq!(decision["kind"], "cancel");
                assert_eq!(decision["reason"], "flatten before the print");
                assert_eq!(decision["order_id"], "grid-1");
            }
        }

        #[tokio::test]
        async fn mixed_cancel_acknowledgements_book_only_named_confirmations() {
            use kraken_paper::spot::account::{Origin, PaperAccount};
            use std::collections::BTreeSet;
            use wiremock::matchers::body_partial_json;

            let server = MockServer::start().await;
            mount_balance(&server, "1000.00").await;
            for (target, ack) in [
                ("OYES", json!({"count": 1})),
                ("OZERO", json!({"count": 0})),
                ("OPENDING", json!({"count": 1, "pending": true})),
                ("42", json!({"count": 3})),
            ] {
                Mock::given(method("POST"))
                    .and(path("/0/private/CancelOrder"))
                    .and(body_partial_json(json!({"txid": target})))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "error": [], "result": ack
                    })))
                    .expect(1)
                    .mount(&server)
                    .await;
            }
            let root = tempfile::tempdir().unwrap();
            let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);
            let account = account_at(root.path());
            for txid in ["OYES", "OZERO", "OPENDING"] {
                Mock::given(method("POST"))
                    .and(path("/0/private/AddOrder"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "error": [], "result": {"txid": [txid], "descr": {"order": "buy limit"}}
                    })))
                    .up_to_n_times(1)
                    .expect(1)
                    .mount(&server)
                    .await;
                let order = master_order(placed(OrderSide::Buy, order()), &account, &ctx)
                    .await
                    .unwrap();
                assert_eq!(order.data["order_id"], txid);
            }
            let out = parse(&[
                "order", "cancel", "OYES", "OZERO", "OPENDING", "42", "--reason", "flatten",
            ])
            .execute(&ctx)
            .await
            .unwrap();
            assert_eq!(out.data["count"], 5);
            assert_eq!(out.data["pending"], true);
            assert_eq!(out.data["cancelled"], json!(["OYES"]));
            assert!(out.data.get("order_id").is_none());
            let log = std::fs::read_to_string(root.path().join(kraken_workspace::DECISIONS_FILE))
                .unwrap();
            let entries: Vec<serde_json::Value> = log
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["order_id"], "OYES");

            let state = PaperAccount::open_at(account.journal(), Origin::Cli)
                .unwrap()
                .into_state()
                .unwrap();
            let open: BTreeSet<_> = state
                .open_orders()
                .iter()
                .map(|order| order.id.as_str())
                .collect();
            assert_eq!(open, BTreeSet::from(["OZERO", "OPENDING"]));
            let cancelled: Vec<_> = state
                .cancelled_orders()
                .iter()
                .map(|order| order.id.as_str())
                .collect();
            assert_eq!(cancelled, ["OYES"]);
        }

        #[tokio::test]
        async fn account_cancel_all_leaves_executions_to_trade_history() {
            use crate::commands::{
                journal_mirror,
                test_support::{mount_query_orders, order_row},
            };
            use kraken_paper::spot::{PaperState, VenueSnapshot};
            use kraken_workspace::session::{FillWindow, VenueFill, heal_window};
            use rust_decimal_macros::dec;

            for (status, volume, count) in [
                ("closed", dec!(0.01), 1),
                ("canceled", dec!(0.004), 1),
                ("canceled", dec!(0.004), 0),
            ] {
                let server = MockServer::start().await;
                mount_balance(&server, "3000.00").await;
                Mock::given(method("POST"))
                    .and(path("/0/private/CancelAll"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "error": [], "result": {"count": count}
                    })))
                    .expect(1)
                    .mount(&server)
                    .await;
                mount_query_orders(&server, json!({
                    "OKNOWN": order_row(json!({"status":status, "vol":"0.01", "vol_exec":volume.to_string(),
                        "cost":(dec!(50000)*volume).to_string(),"fee":"1","price":"50000","closetm":1754550200})),
                    "OCANCELLED": order_row(json!({"status":"canceled","vol_exec":"0","closetm":1754550200})),
                    "OOPEN": order_row(json!({"status":"open","vol_exec":"0"}))
                })).await;
                let root = tempfile::tempdir().unwrap();
                let account = account_at(root.path());
                let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);
                let mut mirror = journal_mirror::open_mirror(&account, &ctx).await.unwrap();
                let placement = placed(OrderSide::Buy, order());
                for id in ["OKNOWN", "OCANCELLED", "OOPEN", "OUNKNOWN"] {
                    journal_mirror::mirror_submitted(
                        &mut mirror,
                        &kraken_types::TxId::new(id),
                        placement.request(),
                        Some(dec!(50000)),
                    );
                }
                drop(mirror);
                let out = parse(&["order", "cancel-all", "--yes"])
                    .execute(&ctx)
                    .await
                    .unwrap();
                assert_eq!(out.data, json!({"count": count, "mode": "live"}));
                let mut mirror = journal_mirror::open_mirror(&account, &ctx).await.unwrap();
                let assert_orders = |state: &PaperState| {
                    let open: Vec<_> = state.open_orders().iter().map(|o| o.id.as_str()).collect();
                    assert_eq!(open, ["OOPEN", "OUNKNOWN"], "{status}");
                    let cancelled: Vec<_> = state
                        .cancelled_orders()
                        .iter()
                        .map(|o| o.id.as_str())
                        .collect();
                    assert_eq!(cancelled, ["OCANCELLED"], "{status}");
                    assert_eq!(state.reserved("USD"), dec!(1000), "{status}");
                };
                let state = mirror.state().unwrap();
                assert_orders(state);
                assert!(state.filled_trades().is_empty(), "{status}");
                let at = chrono::DateTime::from_timestamp(1754550200, 0).unwrap();
                let fill = VenueFill {
                    txid: "TREAL".into(),
                    order_txid: "OKNOWN".into(),
                    pair: "BTC/USD".into(),
                    side: OrderSide::Buy,
                    volume,
                    price: dec!(50000),
                    fee: dec!(0.137),
                    cost: dec!(50000) * volume,
                    time: at,
                };
                for _ in 0..2 {
                    heal_window(
                        &mut mirror,
                        std::slice::from_ref(&fill),
                        VenueSnapshot::unread(),
                        FillWindow { from: at, to: at },
                    )
                    .unwrap();
                }
                let state = mirror.state().unwrap();
                let trades: Vec<_> = state
                    .filled_trades()
                    .iter()
                    .map(|t| (t.id.as_str(), t.order_id.as_str(), t.volume, t.fee))
                    .collect();
                assert_eq!(
                    trades,
                    vec![("TREAL", "OKNOWN", volume, dec!(0.137))],
                    "{status}"
                );
                assert_orders(state);
            }
        }

        /// A journal the sweep cannot read fails the command before Kraken is
        /// asked to cancel anything, rather than closing nothing locally.
        #[tokio::test]
        async fn an_unreadable_journal_fails_cancel_all_before_the_sweep() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/0/private/CancelAll"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [], "result": { "count": 3 }
                })))
                .expect(0)
                .mount(&server)
                .await;
            let root = tempfile::tempdir().unwrap();
            std::fs::write(
                root.path().join(kraken_workspace::JOURNAL_FILE),
                "not a record\n",
            )
            .unwrap();
            let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);

            let err = parse(&["order", "cancel-all"])
                .execute(&ctx)
                .await
                .expect_err("an unreadable journal must surface");

            assert_eq!(err.to_json_envelope()["error"], "parse", "{err}");
        }
    }

    /// Cancels on a live workspace's slice, through the venue: only the orders
    /// it recorded, each venue verdict folded once after the sweep.
    mod live_cancel {
        use super::{
            allocation_gate::{live_workspace, resting},
            mirror_wiring::venue_ctx,
        };
        use crate::commands::{
            Execute as _,
            test_support::{admitted_at, mount_balance, mount_query_orders, order_row, parse},
        };
        use kraken_core::OrderSide;
        use kraken_paper::spot::account::{Origin, PaperAccount};
        use rust_decimal_macros::dec;
        use serde_json::json;
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };

        async fn mount_cancel(server: &MockServer, reply: serde_json::Value, expected: u64) {
            Mock::given(method("POST"))
                .and(path("/0/private/CancelOrder"))
                .respond_with(ResponseTemplate::new(200).set_body_json(reply))
                .expect(expected)
                .mount(server)
                .await;
        }

        fn accepted() -> serde_json::Value {
            json!({ "error": [], "result": { "count": 1 } })
        }

        /// Workspace "prod" under `base`, admitted with keys against `server`.
        fn admitted(server: &MockServer, base: &std::path::Path) -> crate::cli::AppContext {
            admitted_at(&venue_ctx(server.uri(), "test-api-key"), base, Some("prod"))
        }

        fn open_orders(base: &std::path::Path) -> usize {
            let journal =
                kraken_workspace::Workspaces::new(base).journal_path(&"prod".parse().unwrap());
            PaperAccount::open_at(journal, Origin::Cli)
                .unwrap()
                .state()
                .unwrap()
                .open_orders()
                .len()
        }

        #[tokio::test]
        async fn a_partial_cancel_folds_only_after_a_possible_venue_change() {
            use wiremock::matchers::body_partial_json;
            const FIRST: &str = "OCOUNT-00001-AAAAAA";
            const FAILED: &str = "OERROR-00002-BBBBBB";

            for (ack, post_cancel_queries) in [
                (json!({"count": 1, "pending": true}), 1),
                (json!({"count": 0, "pending": true}), 1),
                (json!({"count": 0}), 0),
            ] {
                let server = MockServer::start().await;
                mount_balance(&server, "1000").await;
                mount_query_orders(
                    &server,
                    json!({
                        (FIRST): order_row(json!({})), (FAILED): order_row(json!({}))
                    }),
                )
                .await;
                for (id, response) in [
                    (FIRST, json!({"error": [], "result": ack})),
                    (FAILED, json!({"error": ["EAPI:Permission denied"]})),
                ] {
                    Mock::given(method("POST"))
                        .and(path("/0/private/CancelOrder"))
                        .and(body_partial_json(json!({"txid": id})))
                        .respond_with(ResponseTemplate::new(200).set_body_json(response))
                        .expect(1)
                        .mount(&server)
                        .await;
                }
                let base = tempfile::tempdir().unwrap();
                live_workspace(base.path(), dec!(1000));
                for id in [FIRST, FAILED] {
                    resting(base.path(), id, OrderSide::Buy, dec!(0.001));
                }
                let error = parse(&["order", "cancel", FIRST, FAILED])
                    .execute(&admitted(&server, base.path()))
                    .await
                    .expect_err("the second request was refused");
                let envelope = error.to_json_envelope();
                assert_eq!(envelope["count"], ack["count"]);
                assert_eq!(envelope.get("pending"), ack.get("pending"));
                assert_eq!(envelope.get("verify_first"), ack.get("pending"));
                assert_eq!(envelope["failed"][0]["txid"], FAILED);
                assert!(envelope["failed"][0].get("verify_first").is_none());
                assert_eq!(open_orders(base.path()), 2);

                let calls = server.received_requests().await.unwrap();
                let first_cancel = calls
                    .iter()
                    .position(|r| r.url.path() == "/0/private/CancelOrder")
                    .unwrap();
                let queries = |requests: &[wiremock::Request]| {
                    requests
                        .iter()
                        .filter(|r| r.url.path() == "/0/private/QueryOrders")
                        .count()
                };
                assert_eq!(
                    queries(&calls[..first_cancel]),
                    1,
                    "workspace ownership preflight"
                );
                assert_eq!(
                    queries(&calls[first_cancel..]),
                    post_cancel_queries,
                    "after ack {ack}"
                );
            }
        }

        /// One fold before the sweep, so a venue-closed order is refused as
        /// closed, and one after it.
        #[tokio::test]
        async fn a_live_cancel_folds_once_after_the_sweep_and_reads_the_account_once() {
            let server = MockServer::start().await;
            mount_cancel(&server, accepted(), 1).await;
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "OLIVE0-00001-AAAAAA": order_row(json!({
                        "status": "open", "vol": "0.001", "price": "0"
                    })) }
                })))
                .expect(2)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [], "result": { "ZUSD": "50000.00" }
                })))
                .expect(1)
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(100));
            resting(
                base.path(),
                "OLIVE0-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );

            let out = parse(&["order", "cancel", "OLIVE0-00001-AAAAAA"])
                .execute(&admitted(&server, base.path()))
                .await
                .unwrap();

            assert_eq!(out.data["count"], 1);
            assert_eq!(out.data["reconciled"], true);
            assert_eq!(out.data["backing"]["status"], "backed");
        }

        /// Kraken also answers "no such order" for one that just filled, so the
        /// row stays for `QueryOrders` to fold.
        #[tokio::test]
        async fn a_cancel_the_venue_has_no_record_of_stops_failing_but_keeps_the_row() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_cancel(
                &server,
                json!({ "error": ["EOrder:Unknown order"], "result": null }),
                1,
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(10000));
            resting(
                base.path(),
                "OGHOST-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );

            let out = parse(&["order", "cancel", "OGHOST-00001-AAAAAA"])
                .execute(&admitted(&server, base.path()))
                .await
                .expect("a sweep the venue cannot act on is not a failure");

            assert_eq!(out.data["count"], 0, "nothing was cancelled");
            assert_eq!(out.data["already_gone_at_venue"][0], "OGHOST-00001-AAAAAA");
            assert_eq!(
                open_orders(base.path()),
                1,
                "the order must stay queryable so a fill it may have taken is not lost"
            );
        }

        /// A venue-accepted cancel is not proof nothing executed: Kraken
        /// reports a partly-filled order as `canceled` with `vol_exec` set,
        /// and that execution must reach the ledger. Booking a plain local
        /// cancel here used to release the whole reservation and lose the
        /// fill for good — reconciliation only asks about rows still open.
        #[tokio::test]
        async fn a_cancel_that_partly_filled_folds_the_execution_not_a_plain_cancel() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_cancel(&server, accepted(), 1).await;
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "OPART0-00001-AAAAAA": order_row(json!({
                        "status": "open", "vol": "0.15", "vol_exec": "0.10",
                        "cost": "5000.0", "fee": "13.00", "price": "50000"
                    })) }
                })))
                .up_to_n_times(1)
                .with_priority(1)
                .mount(&server)
                .await;
            mount_query_orders(
                &server,
                json!({ "OPART0-00001-AAAAAA": order_row(json!({
                    "status": "canceled", "vol": "0.15", "vol_exec": "0.10",
                    "cost": "5000.0", "fee": "13.00", "price": "50000"
                })) }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(10000));
            resting(
                base.path(),
                "OPART0-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.15),
            );

            let out = parse(&["order", "cancel", "OPART0-00001-AAAAAA"])
                .execute(&admitted(&server, base.path()))
                .await
                .expect("the venue accepted the cancel");

            assert_eq!(out.data["count"], 1);
            assert_eq!(open_orders(base.path()), 0, "the row is terminal");
            let journal = kraken_workspace::Workspaces::new(base.path())
                .journal_path(&"prod".parse().unwrap());
            let events: Vec<serde_json::Value> = std::fs::read_to_string(journal)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            let fill = events
                .iter()
                .find(|e| e["event"] == "order_filled")
                .expect("the executed 0.10 is a real fill, not a cancel");
            assert_eq!(fill["trade"]["volume"], "0.10");
            assert_eq!(fill["trade"]["fee"], "13.00");
            assert!(
                !events.iter().any(|e| e["event"] == "order_cancelled"),
                "no plain cancel may shadow the execution"
            );
        }

        /// Kraken cancels asynchronously: a venue-accepted cancel whose
        /// QueryOrders answer is still non-terminal leaves the row open —
        /// inventing a terminal state for it would be a guess about real
        /// money, and the next sync folds the truth.
        #[tokio::test]
        async fn a_cancel_the_venue_still_reports_open_leaves_the_row_open() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_cancel(&server, accepted(), 1).await;
            mount_query_orders(
                &server,
                json!({ "OSLOW0-00001-AAAAAA": order_row(json!({
                    "status": "open", "vol": "0.01", "price": "30000"
                })) }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(10000));
            resting(
                base.path(),
                "OSLOW0-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.01),
            );

            let out = parse(&["order", "cancel", "OSLOW0-00001-AAAAAA"])
                .execute(&admitted(&server, base.path()))
                .await
                .expect("the venue accepted the cancel");

            assert_eq!(out.data["count"], 1);
            assert_eq!(
                open_orders(base.path()),
                1,
                "still working at the venue, so still open (and reserved) here"
            );
        }

        #[tokio::test]
        async fn a_cancel_of_an_order_the_workspace_never_placed_never_reaches_the_venue() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_cancel(&server, accepted(), 0).await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(1000));

            let err = parse(&["order", "cancel", "ORDER-FROM-WORKSPACE-A"])
                .execute(&admitted(&server, base.path()))
                .await
                .expect_err("cross-workspace cancellation must refuse locally");

            assert!(err.to_string().contains("not an open order recorded"));
            assert!(err.to_string().contains("'prod'"));
        }

        /// The cancels are real, so a venue that cannot confirm them afterwards
        /// leaves the receipt unreconciled rather than failing the command.
        #[tokio::test]
        async fn a_fold_the_venue_cannot_answer_leaves_the_receipt_unreconciled() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_cancel(&server, accepted(), 1).await;
            // An error Kraken names, not a 5xx: a read retries a 5xx for seconds.
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": ["EGeneral:Internal error"]
                })))
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(100));
            resting(
                base.path(),
                "OLIVE0-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );

            let out = parse(&["order", "cancel", "OLIVE0-00001-AAAAAA"])
                .execute(&admitted(&server, base.path()))
                .await
                .expect("the venue accepted the cancel");

            assert_eq!(out.data["count"], 1);
            assert_eq!(out.data["reconciled"], false);
        }

        #[tokio::test]
        async fn a_live_cancel_all_sweeps_every_recorded_order_through_the_venue() {
            let server = MockServer::start().await;
            mount_cancel(&server, accepted(), 2).await;
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "OLIVE0-00001-AAAAAA": order_row(json!({ "status": "open" })),
                        "OLIVE0-00002-AAAAAA": order_row(json!({ "status": "open" }))
                    }
                })))
                .expect(2)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [], "result": { "ZUSD": "50000.00" }
                })))
                .expect(1)
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(1000));
            resting(
                base.path(),
                "OLIVE0-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );
            resting(
                base.path(),
                "OLIVE0-00002-AAAAAA",
                OrderSide::Buy,
                dec!(0.002),
            );

            let out = parse(&["order", "cancel-all"])
                .execute(&admitted(&server, base.path()))
                .await
                .unwrap();

            assert_eq!(out.data["count"], 2);
            assert_eq!(out.data["workspace"], "prod");
            assert_eq!(out.data["reconciled"], true);
        }

        /// The sync only warns without a key, so the key check must come before
        /// the prompt; a prompt reached first fails `validation` with no TTY.
        #[tokio::test]
        async fn a_live_cancel_all_without_a_key_fails_auth_before_it_asks() {
            let server = MockServer::start().await;
            mount_cancel(&server, accepted(), 0).await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(1000));
            resting(
                base.path(),
                "OLIVE0-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );
            let keyless = crate::commands::test_support::offline_ctx(Some(server.uri()), None);

            let err = parse(&["order", "cancel-all"])
                .execute(&admitted_at(&keyless, base.path(), Some("prod")))
                .await
                .unwrap_err();

            assert_eq!(err.category(), kraken_core::ErrorCategory::Auth, "{err}");
        }
    }

    /// The live allocation gate end to end over [`live_order`]: `expect(0)` on
    /// `AddOrder` proves an unfunded order never reaches the venue.
    mod allocation_gate {
        use super::{
            super::{OrderRequest, Placement, live_order},
            mirror_wiring::venue_ctx,
            order,
        };
        use crate::commands::{
            Execute as _,
            test_support::{admitted_at, mount_balance, mount_query_orders, parse},
        };
        use kraken_core::OrderSide;
        use kraken_paper::spot::account::Origin;
        use rust_decimal::Decimal;
        use rust_decimal_macros::dec;
        use serde_json::json;
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path, query_param},
        };

        pub(super) fn live_workspace(
            base: &std::path::Path,
            capital: Decimal,
        ) -> kraken_workspace::ledger::WorkspaceLedger {
            live_workspace_in(base, capital, "USD")
        }

        fn live_workspace_in(
            base: &std::path::Path,
            capital: Decimal,
            currency: &str,
        ) -> kraken_workspace::ledger::WorkspaceLedger {
            live_workspace_named(base, "prod", capital, currency)
        }

        fn live_workspace_named(
            base: &std::path::Path,
            name: &str,
            capital: Decimal,
            currency: &str,
        ) -> kraken_workspace::ledger::WorkspaceLedger {
            let manifest = kraken_workspace::Workspaces::new(base)
                .create(
                    kraken_workspace::CreateSpec {
                        name: name.parse().unwrap(),
                        capital,
                        currency: currency.into(),
                        mode: kraken_workspace::WorkspaceMode::Live,
                        fees: kraken_paper::spot::FeeRates::DEFAULT,
                        slippage_rate: dec!(0),
                        allowed_pairs: None,
                    },
                    Origin::Cli,
                )
                .unwrap();
            kraken_workspace::ledger::WorkspaceLedger::new(base, manifest).unwrap()
        }

        async fn mount_add_order(server: &MockServer, txid: &str, expected_calls: u64) {
            Mock::given(method("POST"))
                .and(path("/0/private/AddOrder"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [], "result": { "descr": { "order": "buy BTCUSD" }, "txid": [txid] }
                })))
                .expect(expected_calls)
                .mount(server)
                .await;
        }

        fn placed(side: OrderSide, (args, volume): (OrderRequest, Decimal)) -> Placement {
            let request = args.sized(side, volume).unwrap();
            Placement::new(request, args).unwrap()
        }

        fn sized(
            volume: &str,
            price: Option<&str>,
        ) -> (kraken_contract::order::OrderRequest, Decimal) {
            let mut req = order();
            req.pair = "BTC/USD".into();
            match price {
                Some(price) => req.price = Some(price.parse().unwrap()),
                None => {
                    req.r#type = "market".into();
                    req.price = None;
                }
            }
            (req, volume.parse().unwrap())
        }

        /// The demonstrated hole, closed: a 100 USD allocation on a 50,000 USD
        /// account must not fund a 300,000 USD order.
        #[tokio::test]
        async fn an_order_beyond_the_allocation_never_reaches_the_venue() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Buy, sized("5", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("300000 USD does not fit a 100 USD allocation");

            let msg = err.to_string();
            assert!(
                msg.contains("Insufficient USD in live workspace 'prod'"),
                "{msg}"
            );
            assert!(msg.contains("available 100"), "{msg}");
            assert!(msg.contains("required 300000"), "{msg}");
            assert!(
                !msg.contains("may be stale"),
                "a fully reconciled refusal carries no staleness caveat: {msg}"
            );
            // The same facts as typed envelope fields — the agent-facing half
            // of the output contract, normalized (300000, never 300000.0).
            let envelope = err.to_json_envelope();
            assert_eq!(envelope["refusal"], "allocation_budget");
            assert_eq!(envelope["funding"], "USD");
            assert_eq!(envelope["available"], "100");
            assert_eq!(envelope["required"], "300000");
            assert_eq!(envelope["reconciled"], true);
        }

        /// Two live workspaces on one account each record only the orders
        /// placed through them.
        #[tokio::test]
        async fn each_live_workspace_records_only_its_own_orders() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            let base = tempfile::tempdir().unwrap();
            let ctx = venue_ctx(server.uri(), "shared-account-key");
            let journal = |name: &str| {
                let journal = kraken_workspace::Workspaces::new(base.path())
                    .journal_path(&name.parse().unwrap());
                std::fs::read_to_string(journal).unwrap()
            };

            for (name, txid) in [("a", "OWORKA-00001-AAAAAA"), ("b", "OWORKB-00001-AAAAAA")] {
                live_workspace_named(base.path(), name, dec!(100), "USD");
                let _add = Mock::given(method("POST"))
                    .and(path("/0/private/AddOrder"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "error": [], "result": { "descr": { "order": "buy BTCUSD" }, "txid": [txid] }
                    })))
                    .expect(1)
                    .mount_as_scoped(&server)
                    .await;
                parse(&[
                    "order", "buy", "BTC/USD", "0.001", "--type", "limit", "--price", "50000",
                ])
                .execute(&admitted_at(&ctx, base.path(), Some(name)))
                .await
                .unwrap();
            }

            let (a, b) = (journal("a"), journal("b"));
            assert!(a.contains("OWORKA-00001-AAAAAA"), "{a}");
            assert!(!a.contains("OWORKB-00001-AAAAAA"), "{a}");
            assert!(b.contains("OWORKB-00001-AAAAAA"), "{b}");
            assert!(!b.contains("OWORKA-00001-AAAAAA"), "{b}");
        }

        /// The gate bounds the workspace; it does not disable it.
        #[tokio::test]
        async fn an_order_the_allocation_funds_is_submitted() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OFITS0-00001-AAAAAA", 1).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let out = live_order(
                placed(OrderSide::Buy, sized("0.002", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("100 USD funds a 100 USD order — the strict > comparison, as paper");
            assert_eq!(out.data["order_id"], "OFITS0-00001-AAAAAA");
            assert_eq!(out.data["backing"]["status"], "backed");
            // The receipt's spendable carries the order it reports: the whole
            // allocation just went on reserve, so the next order budgets
            // against 0 — not against the pre-order snapshot.
            assert_eq!(out.data["backing"]["spendable"], "0");
        }

        /// Workspace "prod"'s ledger after a reconciled venue fill of `volume`
        /// BTC at 50000.
        fn filled(base: &std::path::Path, side: OrderSide, volume: Decimal) {
            let journal =
                kraken_workspace::Workspaces::new(base).journal_path(&"prod".parse().unwrap());
            let mut account =
                kraken_paper::spot::account::PaperAccount::open_at(journal, Origin::Cli).unwrap();
            let trade = kraken_paper::spot::PaperTrade {
                id: "OHELD0-00001-AAAAAA:fill".into(),
                order_id: "OHELD0-00001-AAAAAA".into(),
                pair: "XBTUSD".into(),
                base: "BTC".into(),
                quote: "USD".into(),
                side,
                volume,
                price: dec!(50000),
                fee: Decimal::ZERO,
                cost: volume * dec!(50000),
                filled_at: chrono::Utc::now(),
                reference_quote: None,
                order_type: None,
            };
            let records = account.stamp(vec![kraken_paper::spot::AccountEvent::OrderFilled {
                trade,
            }]);
            account.append(&records).unwrap();
        }

        /// Workspace "prod"'s ledger with a resting limit order for `volume`
        /// BTC at 50000, as the order path mirrors one.
        pub(super) fn resting(
            base: &std::path::Path,
            txid: &str,
            side: OrderSide,
            volume: Decimal,
        ) {
            let journal =
                kraken_workspace::Workspaces::new(base).journal_path(&"prod".parse().unwrap());
            let mut account =
                kraken_paper::spot::account::PaperAccount::open_at(journal, Origin::Cli).unwrap();
            crate::commands::journal_mirror::mirror_submitted(
                &mut account,
                &kraken_types::TxId::new(txid),
                &kraken_types::trade::OrderRequest::new("BTC/USD", volume, side)
                    .order_type(kraken_types::trade::OrderType::Limit),
                Some(dec!(50000)),
            );
        }

        /// Regression: the exit was refused while `QueryOrders` was down, so
        /// an outage held the user in the position.
        #[tokio::test]
        async fn an_exit_sell_after_a_failed_query_orders_is_not_refused() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OEXIT2-00001-AAAAAA", 1).await;
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": ["EGeneral:Internal error"]
                })))
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            resting(
                base.path(),
                "OBUY00-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let out = live_order(
                placed(OrderSide::Sell, sized("0.001", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("an unconfirmed ledger never blocks an exit the open buy can cover");
            assert_eq!(out.data["order_id"], "OEXIT2-00001-AAAAAA");
        }

        /// Regression: with `QueryOrders` down, a workspace holding no BTC and
        /// one open buy of 0.001 sold 1 BTC of the account's.
        #[tokio::test]
        async fn an_unreconciled_exit_is_bounded_by_what_open_orders_can_acquire() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": ["EGeneral:Internal error"]
                })))
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            resting(
                base.path(),
                "OBUY00-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Sell, sized("1", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the open buy can bring in 0.001 BTC at most");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient BTC"), "{msg}");
            assert!(msg.contains("available 0.001"), "{msg}");
            assert!(
                msg.ends_with(
                    " This order is an exit, so available includes what open orders have filled \
                     or can still acquire."
                ),
                "an exit's figure is a bound, not a stale balance: {msg}"
            );
            assert_eq!(err.to_json_envelope()["reconciled"], false);
        }

        /// Regression: `QueryOrders` answered a 10 BTC buy with nothing
        /// filled and omitted a 0.001 BTC buy, and an exit sold 10 BTC of the
        /// account's. Each order counts by its own answer.
        #[tokio::test]
        async fn a_partly_answered_exit_is_bounded_by_the_unanswered_orders() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OEXIT6-00001-AAAAAA", 1).await;
            mount_query_orders(
                &server,
                json!({
                    "OBUY00-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "10", "vol_exec": "0",
                        "cost": "0", "fee": "0", "price": "0"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            resting(base.path(), "OBUY00-00001-AAAAAA", OrderSide::Buy, dec!(10));
            resting(
                base.path(),
                "OBUY00-00002-AAAAAA",
                OrderSide::Buy,
                dec!(0.001),
            );
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Sell, sized("10", Some("70000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the answered buy filled nothing");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient BTC"), "{msg}");
            assert!(msg.contains("available 0.001,"), "{msg}");

            let out = live_order(
                placed(OrderSide::Sell, sized("0.001", Some("70000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("the unanswered buy may have filled all 0.001 BTC");
            assert_eq!(out.data["order_id"], "OEXIT6-00001-AAAAAA");
        }

        /// Answers `QueryOrders` with these rows, in `test_support::order_row`
        /// form.
        /// Regression: each exit sell of the same 0.6 BTC fill passed, because
        /// the free balance clamped at zero before the fill was added.
        #[tokio::test]
        async fn a_second_exit_cannot_spend_the_same_unfolded_fill() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OEXIT4-00001-AAAAAA", 1).await;
            mount_query_orders(
                &server,
                json!({
                    "OBUY00-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "1", "vol_exec": "0.6",
                        "cost": "30000", "fee": "0", "price": "50000"
                    })),
                    "OEXIT4-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "0.6"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(50000));
            resting(base.path(), "OBUY00-00001-AAAAAA", OrderSide::Buy, dec!(1));
            let ctx = venue_ctx(server.uri(), "test-api-key");
            let exit = || placed(OrderSide::Sell, sized("0.6", Some("70000")));

            live_order(exit(), &manifest, &ctx)
                .await
                .expect("the first exit sells the filled 0.6 BTC");
            let err = live_order(exit(), &manifest, &ctx)
                .await
                .expect_err("the resting exit already reserves that fill");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient BTC"), "{msg}");
            assert!(msg.contains("available 0,"), "{msg}");
        }

        /// Books the open buy's whole fill into workspace "prod"'s ledger when
        /// the sync reads the balance: another process folding it between this
        /// order's sync and its mirror lock.
        struct FoldOnBalance {
            journal: std::path::PathBuf,
        }

        impl wiremock::Respond for FoldOnBalance {
            fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
                let mut account = kraken_paper::spot::account::PaperAccount::open_at(
                    self.journal.clone(),
                    Origin::Cli,
                )
                .unwrap();
                let trade = kraken_paper::spot::PaperTrade {
                    id: "OBUY00-00001-AAAAAA:fill".into(),
                    order_id: "OBUY00-00001-AAAAAA".into(),
                    pair: "XBTUSD".into(),
                    base: "BTC".into(),
                    quote: "USD".into(),
                    side: OrderSide::Buy,
                    volume: dec!(0.002),
                    price: dec!(50000),
                    fee: Decimal::ZERO,
                    cost: dec!(100),
                    filled_at: chrono::Utc::now(),
                    reference_quote: None,
                    order_type: None,
                };
                let records = account.stamp(vec![kraken_paper::spot::AccountEvent::OrderFilled {
                    trade,
                }]);
                account.append(&records).unwrap();
                ResponseTemplate::new(200).set_body_json(json!({
                    "error": [], "result": { "ZUSD": "50000.00" }
                }))
            }
        }

        /// Regression: a fill folded after the sync counted once in the ledger
        /// and again as unfolded.
        #[tokio::test]
        async fn a_fill_folded_after_the_sync_counts_once() {
            let server = MockServer::start().await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            resting(
                base.path(),
                "OBUY00-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.002),
            );
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(FoldOnBalance {
                    journal: kraken_workspace::Workspaces::new(base.path())
                        .journal_path(&"prod".parse().unwrap()),
                })
                .mount(&server)
                .await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            mount_query_orders(
                &server,
                json!({
                    "OBUY00-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "0.002", "vol_exec": "0.0012",
                        "cost": "60", "fee": "0", "price": "50000"
                    }))
                }),
            )
            .await;
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Sell, sized("0.0032", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the ledger holds the whole 0.002 fill, and nothing more");
            let msg = err.to_string();
            assert!(msg.contains("available 0.002,"), "{msg}");
        }

        /// Regression: 0.6 of an open 1 BTC buy had filled, and the ledger,
        /// which books it only when the buy closes, refused to sell it.
        #[tokio::test]
        async fn an_exit_sell_may_spend_what_an_open_buy_has_filled() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OEXIT3-00001-AAAAAA", 1).await;
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "OBUY00-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                            "status": "open", "vol": "0.002", "vol_exec": "0.0012",
                            "cost": "60", "fee": "0", "price": "50000"
                        }))
                    }
                })))
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            resting(
                base.path(),
                "OBUY00-00001-AAAAAA",
                OrderSide::Buy,
                dec!(0.002),
            );
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Sell, sized("0.0013", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("only 0.0012 of the buy has filled");
            let msg = err.to_string();
            assert!(msg.contains("available 0.0012"), "{msg}");

            let out = live_order(
                placed(OrderSide::Sell, sized("0.0012", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("the filled part of the open buy is the workspace's to sell");
            assert_eq!(out.data["order_id"], "OEXIT3-00001-AAAAAA");
        }

        /// Regression: a 100 USD workspace holding no BTC sold 1 BTC of the
        /// account's, and the gate said `backed`. The exit is exempt from
        /// `ensure_backed`, not from the ledger.
        #[tokio::test]
        async fn a_sell_of_what_the_ledger_does_not_hold_never_reaches_the_venue() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Sell, sized("1", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the workspace holds no BTC to sell");
            let msg = err.to_string();
            assert!(
                msg.contains("Insufficient BTC in live workspace 'prod'"),
                "{msg}"
            );
            assert!(msg.contains("available 0"), "{msg}");
        }

        #[tokio::test]
        async fn a_sell_of_what_the_ledger_holds_is_submitted() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OEXIT0-00001-AAAAAA", 1).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            filled(base.path(), OrderSide::Buy, dec!(0.001));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let out = live_order(
                placed(OrderSide::Sell, sized("0.001", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("selling the BTC it bought pays the USD allocation back in");
            assert_eq!(out.data["order_id"], "OEXIT0-00001-AAAAAA");
        }

        /// Kraken prices `+10` off the last trade: read as 10, one BTC passed
        /// a 100 USD allocation.
        #[tokio::test]
        async fn a_relative_price_never_reaches_the_venue() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            for relative in ["+10", "-10", "+2%"] {
                let err = live_order(
                    placed(OrderSide::Buy, sized("1", Some(relative))),
                    &manifest,
                    &ctx,
                )
                .await
                .expect_err("a live workspace cannot cost a relative price");
                assert_eq!(err.to_json_envelope()["error"], "validation", "{relative}");
                assert!(err.to_string().contains("relative"), "{relative}: {err}");
            }
        }

        /// An unpriceable market buy fails closed: it must not become the one
        /// order shape that bypasses the budget.
        #[tokio::test]
        async fn an_unpriceable_market_buy_fails_closed() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            // No Ticker mock: the quote fetch fails.
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(
                placed(OrderSide::Buy, sized("0.001", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("no quote, no order — fail closed");
        }

        /// A resting order's reservation is spending already committed: the
        /// next order is checked against what is left, not the whole
        /// allocation.
        #[tokio::test]
        async fn a_resting_reservation_counts_against_the_next_order() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OREST0-00001-AAAAAA", 1).await;
            // The second order's sync asks the venue about the resting order;
            // still working, so its reservation stands.
            mount_query_orders(
                &server,
                json!({
                    "OREST0-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "0.0012", "vol_exec": "0",
                        "cost": "0", "fee": "0", "price": "0"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            // 0.0012 × 50000 = 60 of the 100 rests.
            live_order(
                placed(OrderSide::Buy, sized("0.0012", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("60 USD fits the fresh allocation");

            // 0.001 × 50000 = 50 does not fit the 40 left.
            let err = live_order(
                placed(OrderSide::Buy, sized("0.001", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("50 USD does not fit the 40 left free of the reservation");
            let msg = err.to_string();
            assert!(msg.contains("available 40"), "{msg}");
            assert!(msg.contains("required 50"), "{msg}");
        }

        /// A refusal off a ledger the venue could not confirm says so: the
        /// available figure may be stale, and hiding that would misdirect the
        /// user's next move.
        #[tokio::test]
        async fn an_unreconciled_refusal_discloses_staleness() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OSTALE-00001-AAAAAA", 1).await;
            // QueryOrders fails the second command's sync: an error Kraken
            // names, not a 5xx, which a read retries for seconds.
            Mock::given(method("POST"))
                .and(path("/0/private/QueryOrders"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": ["EGeneral:Internal error"]
                })))
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(
                placed(OrderSide::Buy, sized("0.0012", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("the first order fits");

            let err = live_order(
                placed(OrderSide::Buy, sized("0.001", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the reservation still counts on the stale ledger");
            assert!(err.to_string().contains("may be stale"), "{err}");
            assert_eq!(
                err.to_json_envelope()["reconciled"],
                false,
                "staleness is a typed field, not just prose"
            );
        }

        /// `--validate` is a dry run of the real submission, so it reports the
        /// same refusal the real order would hit.
        #[tokio::test]
        async fn a_validate_order_is_gated_the_same_way() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let mut req = sized("5", Some("60000"));
            req.0.validate = true;
            let err = live_order(placed(OrderSide::Buy, req), &manifest, &ctx)
                .await
                .expect_err("a dry run reports what the real submission would hit");
            assert!(
                err.to_string()
                    .contains("Insufficient USD in live workspace 'prod'"),
                "{err}"
            );
        }

        /// The venue ignores a market order's price, so gating at one would let
        /// `--price 0.01` walk an arbitrarily large market buy through: it is
        /// refused before any read or venue call.
        #[tokio::test]
        async fn a_market_buy_with_a_price_never_reaches_the_venue() {
            let server = MockServer::start().await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(100));
            let ctx = admitted_at(
                &venue_ctx(server.uri(), "test-api-key"),
                base.path(),
                Some("prod"),
            );

            let err = parse(&[
                "order", "buy", "BTC/USD", "5", "--type", "market", "--price", "0.01",
            ])
            .execute(&ctx)
            .await
            .expect_err("a market order takes no price");

            assert_eq!(err.to_json_envelope()["error"], "validation", "{err}");
            assert!(server.received_requests().await.unwrap().is_empty());
        }

        /// Regression: an XTZ/USD market buy was priced at the Threshold
        /// market (`TUSD`), so 1000 XTZ passed a 99 USD allocation.
        #[tokio::test]
        async fn a_tezos_market_buy_is_priced_at_the_tezos_market() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            Mock::given(method("GET"))
                .and(path("/0/public/Ticker"))
                .and(query_param("pair", "XTZUSD"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "XTZUSD": crate::commands::test_support::ticker_row("0.60", "0.59")
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let mut req = sized("1000", None);
            req.0.pair = "XTZ/USD".into();
            let err = live_order(placed(OrderSide::Buy, req), &manifest, &ctx)
                .await
                .expect_err("1000 XTZ at the 0.60 ask is 600 USD");
            assert!(err.to_string().contains("required 600"), "{err}");
        }

        /// A limit buy without a price is refused before anything is opened
        /// or sent — the paper path refuses the same shape.
        #[tokio::test]
        async fn a_limit_buy_without_a_price_is_refused() {
            let server = MockServer::start().await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            live_workspace(base.path(), dec!(100));
            let ctx = admitted_at(
                &venue_ctx(server.uri(), "test-api-key"),
                base.path(),
                Some("prod"),
            );

            let err = parse(&["order", "buy", "BTC/USD", "1", "--type", "limit"])
                .execute(&ctx)
                .await
                .expect_err("a limit order names its price");

            assert!(err.to_string().contains("require a `price`"), "{err}");
            assert!(server.received_requests().await.unwrap().is_empty());
        }

        /// In a base-denominated workspace the sell spends the allocation
        /// itself.
        #[tokio::test]
        async fn a_base_denominated_workspace_gates_the_sell() {
            let server = MockServer::start().await;
            // The account genuinely holds the BTC claim: the refusal below
            // must come from the allocation gate, not from ensure_backed.
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "ZUSD": "50000.00", "XXBT": "10.0" }
                })))
                .mount(&server)
                .await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace_in(base.path(), dec!(2), "BTC");
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Sell, sized("5", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("selling 5 BTC does not fit a 2 BTC allocation");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient BTC"), "{msg}");
            assert!(msg.contains("available 2"), "{msg}");
            assert!(msg.contains("required 5"), "{msg}");

            // The exit is the buy here: exempt from ensure_backed, not from the
            // ledger, which holds no USD to pay for it.
            let err = live_order(
                placed(OrderSide::Buy, sized("5", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the ledger holds no USD to buy BTC back with");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient USD"), "{msg}");
            assert!(msg.contains("available 0"), "{msg}");
        }

        /// Regression: an exit buy could spend the fee on a partly filled
        /// open sell, which the ledger never books.
        #[tokio::test]
        async fn an_unfolded_sell_pays_in_its_cost_less_the_fee() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "ZUSD": "50000.00", "XXBT": "10.0" }
                })))
                .mount(&server)
                .await;
            mount_add_order(&server, "OEXIT5-00001-AAAAAA", 1).await;
            mount_query_orders(
                &server,
                json!({
                    "OSELL0-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "1", "vol_exec": "0.5",
                        "cost": "30000", "fee": "78", "price": "60000"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace_in(base.path(), dec!(2), "BTC");
            resting(base.path(), "OSELL0-00001-AAAAAA", OrderSide::Sell, dec!(1));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Buy, sized("0.5", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("the gross 30000 USD includes the 78 USD fee");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient USD"), "{msg}");
            assert!(msg.contains("available 29922,"), "{msg}");

            let out = live_order(
                placed(OrderSide::Buy, sized("0.4987", Some("60000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("29922 USD is what the filled half of the sell pays in");
            assert_eq!(out.data["order_id"], "OEXIT5-00001-AAAAAA");
        }

        /// A market order's reservation is booked at the ask estimate the
        /// gate admitted it at, so the receipt's re-read spendable already
        /// carries the spend — an agent is never told the money it just
        /// committed is still free.
        #[tokio::test]
        async fn a_market_receipt_deducts_its_own_priced_spend() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OMKT00-00001-AAAAAA", 1).await;
            Mock::given(method("GET"))
                .and(path("/0/public/Ticker"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "XXBTZUSD": crate::commands::test_support::ticker_row("60000.0", "59999.0")
                    }
                })))
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            // 0.0005 × 60000 ask = 30 USD of the 100.
            let out = live_order(
                placed(OrderSide::Buy, sized("0.0005", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect("30 USD at the ask fits the allocation");
            assert_eq!(out.data["backing"]["spendable"], "70");
        }

        /// The demonstrated bypass, closed: while the venue still reports a
        /// market buy working, its ask-priced reservation stands, so a second
        /// order cannot pass the funds gate against the pre-spend ledger.
        #[tokio::test]
        async fn a_pending_market_buy_counts_against_the_next_order() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OMKTP0-00001-AAAAAA", 1).await;
            Mock::given(method("GET"))
                .and(path("/0/public/Ticker"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "XXBTZUSD": crate::commands::test_support::ticker_row("60000.0", "59999.0")
                    }
                })))
                .mount(&server)
                .await;
            // The second order's sync asks about the pending market order;
            // nothing terminal has folded, so the reservation stands.
            mount_query_orders(
                &server,
                json!({
                    "OMKTP0-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "pending", "vol": "0.001", "vol_exec": "0",
                        "cost": "0", "fee": "0", "price": "0"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            // 0.001 × 60000 ask = 60 of the 100.
            live_order(
                placed(OrderSide::Buy, sized("0.001", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect("60 USD at the ask fits the fresh allocation");

            // Another 60 does not fit the 40 left free of the reservation.
            let err = live_order(
                placed(OrderSide::Buy, sized("0.001", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("a pending market spend is not free money");
            let msg = err.to_string();
            assert!(msg.contains("available 40"), "{msg}");
            assert!(msg.contains("required 60"), "{msg}");
        }

        /// A pending market sell reserves its base volume — known exactly,
        /// no estimate involved — so a base-denominated allocation cannot be
        /// spent twice while the venue still reports the first sell working.
        #[tokio::test]
        async fn a_pending_market_sell_counts_against_the_next_order() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "ZUSD": "50000.00", "XXBT": "10.0" }
                })))
                .mount(&server)
                .await;
            mount_add_order(&server, "OMKTS0-00001-AAAAAA", 1).await;
            mount_query_orders(
                &server,
                json!({
                    "OMKTS0-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "open", "vol": "1.5", "vol_exec": "0",
                        "cost": "0", "fee": "0", "price": "0"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace_in(base.path(), dec!(2), "BTC");
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(placed(OrderSide::Sell, sized("1.5", None)), &manifest, &ctx)
                .await
                .expect("1.5 BTC fits the fresh 2 BTC allocation");

            let err = live_order(placed(OrderSide::Sell, sized("1", None)), &manifest, &ctx)
                .await
                .expect_err("1 BTC does not fit the 0.5 left free of the pending sell");
            let msg = err.to_string();
            assert!(msg.contains("available 0.5"), "{msg}");
            assert!(msg.contains("required 1"), "{msg}");
        }

        /// The mirrored reservation of workspace "prod"'s one submitted
        /// order, as `(asset, amount)`.
        fn mirrored_reservation(base: &std::path::Path) -> (String, Decimal) {
            let journal =
                kraken_workspace::Workspaces::new(base).journal_path(&"prod".parse().unwrap());
            let submitted = std::fs::read_to_string(journal)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
                .find(|e| e["event"] == "order_submitted")
                .expect("venue order mirrored");
            (
                submitted["order"]["reserved_asset"]
                    .as_str()
                    .unwrap()
                    .into(),
                submitted["order"]["reserved_amount"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap(),
            )
        }

        /// The exit doctrine skips the refusal, not the ledger: a pending
        /// exit market sell still holds real funds at the venue, so it books
        /// its base volume — known exactly, no pricing round-trip — and the
        /// next order that spends that asset budgets against what is left.
        #[tokio::test]
        async fn an_exit_market_sell_reserves_its_base_volume() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "OEXITM-00001-AAAAAA", 1).await;
            // No Ticker mock: the exit sell must not need one.
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            filled(base.path(), OrderSide::Buy, dec!(0.001));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(
                placed(OrderSide::Sell, sized("0.001", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect("selling the BTC it holds pays the USD allocation back in");
            assert_eq!(
                mirrored_reservation(base.path()),
                ("BTC".to_string(), dec!(0.001))
            );
        }

        /// An exit market buy spends the quote leg, so its reservation needs
        /// a price: the venue's ask, fetched best-effort.
        #[tokio::test]
        async fn an_exit_market_buy_reserves_at_the_ask() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "ZUSD": "50000.00", "XXBT": "10.0" }
                })))
                .mount(&server)
                .await;
            mount_add_order(&server, "OEXITB-00001-AAAAAA", 1).await;
            Mock::given(method("GET"))
                .and(path("/0/public/Ticker"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": {
                        "XXBTZUSD": crate::commands::test_support::ticker_row("60000.0", "59999.0")
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace_in(base.path(), dec!(2), "BTC");
            filled(base.path(), OrderSide::Sell, dec!(0.01));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(
                placed(OrderSide::Buy, sized("0.001", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect("buying BTC with the USD it holds pays the allocation back in");
            assert_eq!(
                mirrored_reservation(base.path()),
                ("USD".to_string(), dec!(60))
            );
        }

        /// An unpriceable exit market buy still reaches the venue: the exit
        /// doctrine outranks the reservation, which books nothing rather
        /// than blocking the way out. The gated shape of the same failure
        /// fails closed — see `an_unpriceable_market_buy_fails_closed`.
        #[tokio::test]
        async fn an_unpriceable_exit_market_buy_is_still_submitted() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "ZUSD": "50000.00", "XXBT": "10.0" }
                })))
                .mount(&server)
                .await;
            mount_add_order(&server, "OEXITU-00001-AAAAAA", 1).await;
            // No Ticker mock: the ask fetch fails.
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace_in(base.path(), dec!(2), "BTC");
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(
                placed(OrderSide::Buy, sized("0.001", None)),
                &manifest,
                &ctx,
            )
            .await
            .expect("an unreadable ask must not block the exit");
            let (_, amount) = mirrored_reservation(base.path());
            assert_eq!(amount, Decimal::ZERO, "unpriceable, so nothing is booked");
        }

        /// A workspace that converted part of its allocation into position
        /// stays backed: its claim on the account is what the ledger still
        /// holds of the allocation asset, not the original capital — the
        /// spent part left the account with the fill it funded.
        #[tokio::test]
        async fn an_invested_allocation_is_still_backed_by_what_remains() {
            let server = MockServer::start().await;
            // A tightly allocated account: it holds exactly the allocation,
            // then exactly what the ledger says is left after the fill.
            Mock::given(method("POST"))
                .and(path("/0/private/Balance"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "error": [],
                    "result": { "ZUSD": "100.00" }
                })))
                .up_to_n_times(1)
                .mount(&server)
                .await;
            mount_balance(&server, "40.00").await;
            mount_add_order(&server, "OINV00-00001-AAAAAA", 2).await;
            // The second order's sync folds the first order's fill: 60 USD
            // became BTC and left the account.
            mount_query_orders(
                &server,
                json!({
                    "OINV00-00001-AAAAAA": crate::commands::test_support::order_row(json!({
                        "status": "closed", "vol": "0.0012", "vol_exec": "0.0012",
                        "cost": "60.0", "fee": "0", "price": "50000"
                    }))
                }),
            )
            .await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            live_order(
                placed(OrderSide::Buy, sized("0.0012", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("60 USD fits the fresh allocation");

            // 30 of the 40 still in USD; charging the nominal 100 against
            // the account would refuse this as over-allocated.
            let out = live_order(
                placed(OrderSide::Buy, sized("0.0006", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("the invested allocation is not an over-allocation");
            assert_eq!(out.data["backing"]["status"], "backed");
        }

        /// The over-allocated refusal end to end: the third refusal kind's
        /// envelope tag and backing payload are a routing contract like the
        /// other two.
        #[tokio::test]
        async fn an_over_allocated_refusal_carries_its_tag_and_backing() {
            let server = MockServer::start().await;
            // The account holds 50 against a 100 USD claim.
            mount_balance(&server, "50.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Buy, sized("0.0001", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("an over-allocated workspace stops spending");
            let envelope = err.to_json_envelope();
            assert_eq!(envelope["error"], "validation");
            assert_eq!(envelope["refusal"], "over_allocated");
            assert_eq!(envelope["workspace"], "prod");
            assert_eq!(envelope["backing"]["status"], "over_allocated");
            assert_eq!(envelope["backing"]["unallocated"], "-50.00");
        }

        /// An unreadable venue balance stops spending — the same direction
        /// `workspace create` fails on the same condition — but never the
        /// exit: an outage must not trap a position.
        #[tokio::test]
        async fn an_unverifiable_backing_stops_spending_but_never_the_exit() {
            let server = MockServer::start().await;
            // No Balance mock: the read fails, so backing is unverified.
            mount_add_order(&server, "OEXIT1-00001-AAAAAA", 1).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            filled(base.path(), OrderSide::Buy, dec!(0.001));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let err = live_order(
                placed(OrderSide::Buy, sized("0.001", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect_err("an order the allocation would fund still needs a readable account");
            assert!(
                err.to_string()
                    .contains("cannot verify the account behind its allocation"),
                "{err}"
            );
            let envelope = err.to_json_envelope();
            assert_eq!(envelope["refusal"], "unverified");
            assert!(
                envelope["backing"]["account"].is_null(),
                "the backing object rides the refusal: {envelope}"
            );

            live_order(
                placed(OrderSide::Sell, sized("0.001", Some("50000"))),
                &manifest,
                &ctx,
            )
            .await
            .expect("the exit stays open through an outage");
        }

        /// A pair carrying the allocated asset on NEITHER leg is spending,
        /// and it is checked in the order's own funding asset — which the
        /// ledger holds none of. Paper refuses the same way.
        #[tokio::test]
        async fn a_pair_off_the_allocation_is_gated_in_its_own_funding_asset() {
            let server = MockServer::start().await;
            mount_balance(&server, "50000.00").await;
            mount_add_order(&server, "ONEVER-00000-000000", 0).await;
            let base = tempfile::tempdir().unwrap();
            let manifest = live_workspace(base.path(), dec!(100));
            let ctx = venue_ctx(server.uri(), "test-api-key");

            let mut req = sized("1", Some("0.05"));
            req.0.pair = "ETH/BTC".into();
            let err = live_order(placed(OrderSide::Buy, req), &manifest, &ctx)
                .await
                .expect_err("a USD ledger holds no BTC to fund an ETH/BTC buy");
            let msg = err.to_string();
            assert!(msg.contains("Insufficient BTC"), "{msg}");
            assert!(msg.contains("available 0"), "{msg}");
        }
    }
}
