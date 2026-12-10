//! Local evidence mirror for live venue activity.
//!
//! The venue remains authoritative; transaction-ID reconciliation repairs
//! missed local observations.

use crate::{cli::AppContext, errors::Result, output::CommandOutput};
use chrono::Utc;
use kraken_paper::spot::{
    AccountEvent, FillSource, PaperOrder, PaperState, SpotError, VenueSnapshot,
    account::PaperAccount,
};
use kraken_types::{AssetCode, TxId, VenuePair, trade::OrderRequest};
use kraken_workspace::{
    Ledger, WorkspaceMode, WorkspaceName,
    allocation::{LiveAllocation, Reconciliation, UnfoldedFills},
    backing::{AccountBehind, Backing},
    ledger::{Heal, Opening, WorkspaceLedger},
    session::VenueOutcome,
};
use rust_decimal::Decimal;
use std::path::{Path, PathBuf};

/// Locks before the venue call, so a busy journal refuses before money moves.
/// Only the whole account's fresh journal is anchored with venue balances; an
/// offline snapshot is disclosed, never guessed.
pub(crate) async fn open_mirror(ledger: &Ledger, ctx: &AppContext) -> Result<PaperAccount> {
    let mut account = PaperAccount::open_at(ledger.journal(), ctx.origin())?;
    let anchors = match ledger.opening() {
        Opening::Attach => !account.is_initialized(),
        Opening::Sync | Opening::AsRecorded => false,
    };
    if anchors {
        account.attach(fetch_snapshot(ctx).await)?;
    }
    Ok(account)
}

async fn fetch_snapshot(ctx: &AppContext) -> VenueSnapshot {
    venue_snapshot(ctx).await.unwrap_or_else(|err| {
        tracing::warn!(%err, "could not fetch the venue balance snapshot; anchoring incomplete");
        VenueSnapshot::unread()
    })
}

/// The account's balances as one complete snapshot. Every snapshot the journal
/// lands is read here, so each asset keeps one spelling: the modern code, not
/// the venue's legacy X/Z form.
pub(crate) async fn venue_snapshot(ctx: &AppContext) -> Result<VenueSnapshot> {
    Ok(VenueSnapshot {
        balances: ctx.venues.spot().account().balances_by_asset().await?,
        complete: true,
        anchor: None,
    })
}

/// The account's balance in one asset, or `None` when the venue could not be
/// read. Callers must treat `None` as "unknown", never as zero.
pub(crate) async fn account_balance(ctx: &AppContext, asset: &str) -> Option<Decimal> {
    match ctx.venues.spot().account().balances_by_asset().await {
        // The venue answers sparsely: an asset the account holds none of is
        // absent rather than zero. That absence is still a figure the
        // allocation can be checked against, so it must not collapse into the
        // `None` that means "unread" — an over-allocated workspace would read
        // as merely unverified and keep spending.
        Ok(balances) => Some(balances.get(asset).copied().unwrap_or(Decimal::ZERO)),
        Err(err) => {
            tracing::warn!(%err, asset, "could not read the account balance");
            None
        }
    }
}

/// A live workspace's ledger levelled against the venue, and the allocation
/// gate that levelling left.
#[derive(Debug, Clone)]
pub(crate) struct LiveSync {
    allocation: LiveAllocation,
    /// The workspace ledger as the reconciliation pass left it.
    ledger: PaperState,
}

impl LiveSync {
    /// What `fold` left of `workspace`'s ledger, set against the account
    /// `behind` it.
    pub(crate) fn new(
        workspace: &WorkspaceLedger,
        fold: Reconciliation,
        ledger: PaperState,
        behind: &AccountBehind,
    ) -> Self {
        Self {
            allocation: LiveAllocation::levelled(workspace, &ledger, behind, fold),
            ledger,
        }
    }

    /// A sync whose backing the caller already measured. `workspace create` and
    /// `workspace promote` check the allocation before committing to it, and
    /// the venue balance behind that check is a round-trip worth paying for
    /// once.
    pub(crate) async fn with_measured_backing(
        ctx: &AppContext,
        workspace: &WorkspaceLedger,
        backing: Backing,
    ) -> Result<Self> {
        let Reconciled { account, fold } = open_reconciled(ctx, workspace.journal()).await?;
        Ok(Self {
            allocation: LiveAllocation::new(workspace.name().clone(), backing, fold),
            ledger: account.into_state()?,
        })
    }

    /// Disclose this sync on the output of the command that ran it. Every live
    /// workspace command ends here, so what a caller must reveal about a
    /// real-money read is decided once rather than per command.
    ///
    /// `spendable` is the number an agent sizes the next order against —
    /// the ledger's allocation-asset balance free of reservations — surfaced
    /// here so budgeting never needs a refusal round-trip to discover it.
    pub(crate) fn stamp(&self, out: &mut CommandOutput) {
        self.stamp_with_spendable(out, self.allocation.spendable(&self.ledger));
    }

    /// [`Self::stamp`] with a fresher spendable figure than this sync's own —
    /// a receipt quoting the pre-order figure would tell an agent the money it
    /// just committed is still free.
    pub(crate) fn stamp_with_spendable(&self, out: &mut CommandOutput, spendable: Decimal) {
        out.stamp_live_workspace(
            self.allocation.workspace().as_ref(),
            self.allocation.backing(),
            self.allocation.reconciled(),
            spendable.normalize(),
        );
    }

    /// The gate an order on this workspace passes before the venue sees it.
    pub(crate) fn allocation(&self) -> &LiveAllocation {
        &self.allocation
    }

    pub(crate) fn ledger(&self) -> &PaperState {
        &self.ledger
    }
}

/// Level a live workspace's ledger with the venue, then measure its backing.
/// The journal's lock is released before returning: the caller's own read of
/// it would self-reject beside a held one.
pub(crate) async fn sync_live_workspace(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
) -> Result<LiveSync> {
    let Reconciled { account, fold } = open_reconciled(ctx, workspace.journal()).await?;
    let ledger = account.into_state()?;
    let behind = account_behind(ctx, workspace).await?;
    Ok(LiveSync::new(workspace, fold, ledger, &behind))
}

/// A journal the venue's verdict on its open orders was folded into, its
/// writer lock still held.
pub(crate) struct Reconciled {
    pub(crate) account: PaperAccount,
    pub(crate) fold: Reconciliation,
}

pub(crate) async fn open_reconciled(ctx: &AppContext, journal: PathBuf) -> Result<Reconciled> {
    let mut account = PaperAccount::open_at(journal, ctx.origin())?;
    let fold = reconcile_open_orders(&mut account, Heal::TxidFold, ctx).await?;
    Ok(Reconciled { account, fold })
}

/// The account behind `workspace`'s allocation, read once. A manifest written
/// before currencies were stored in modern form still reads its modern balance.
pub(crate) async fn account_behind(
    ctx: &AppContext,
    workspace: &WorkspaceLedger,
) -> Result<AccountBehind> {
    let asset = AssetCode::from_wire(&workspace.manifest().currency);
    account_behind_for(ctx, workspace.root(), workspace.name(), asset).await
}

async fn account_behind_for(
    ctx: &AppContext,
    root: &Path,
    name: &WorkspaceName,
    asset: AssetCode,
) -> Result<AccountBehind> {
    let held = account_balance(ctx, asset.as_str()).await;
    // Neighbours count at nominal capital: reading their journals would contend
    // their writer locks on every order. Over-counting is the safe direction.
    let elsewhere =
        kraken_workspace::Workspaces::new(root).allocated_elsewhere(name, asset.as_str())?;
    Ok(AccountBehind::new(asset, held, elsewhere))
}

/// Apart from reconciliation so `workspace create --mode live` and `workspace
/// promote` check an allocation with one venue balance round-trip.
pub(crate) async fn measure_backing(
    ctx: &AppContext,
    root: &Path,
    name: &WorkspaceName,
    claim: Decimal,
    asset: AssetCode,
) -> Result<Backing> {
    Ok(account_behind_for(ctx, root, name, asset)
        .await?
        .backing(claim))
}

/// A read of a workspace's journal. A live one is announced and levelled with
/// the venue first, so the read sees the venue's verdict on its orders rather
/// than the CLI's last local guess; a paper one needs neither.
pub(crate) struct WorkspaceRead(Option<LiveSync>);

impl WorkspaceRead {
    /// Announce and level `workspace` when it is live. The sync takes the
    /// journal's writer lock, so it runs before the read opens the journal.
    pub(crate) async fn prepare(ctx: &AppContext, workspace: &WorkspaceLedger) -> Result<Self> {
        match workspace.mode() {
            WorkspaceMode::Paper => Ok(Self(None)),
            WorkspaceMode::Live => {
                super::workspace_guard::warn_live_workspace(workspace, &ctx.venues.spot_account());
                Ok(Self(Some(sync_live_workspace(ctx, workspace).await?)))
            }
        }
    }

    /// Where the read's fills come from: a live ledger holds only the venue's.
    pub(crate) fn fill_source(&self) -> FillSource {
        match self.0 {
            Some(_) => FillSource::Venue,
            None => FillSource::Simulated,
        }
    }

    /// Disclose a live read's sync on `out`; a paper read leaves it as it is.
    pub(crate) fn stamp(self, out: &mut CommandOutput) {
        if let Some(sync) = self.0 {
            sync.stamp(out);
        }
    }

    /// Name `workspace` on `out`, with a live read's sync disclosure.
    pub(crate) fn stamp_workspace(self, out: &mut CommandOutput, workspace: &WorkspaceLedger) {
        match self.0 {
            Some(sync) => sync.stamp(out),
            None => out.stamp_workspace(workspace.name().as_ref()),
        }
    }
}

/// Record a venue-accepted order. Best-effort by design: the venue holds
/// the truth, and a local disk fault must never unreport a real order —
/// reconciliation heals the gap by txid.
///
/// `valuation` funds a buy's reservation: a limit order's own price, or the
/// ask estimate its market order was admitted at — `None` books none. A
/// sell's reservation is its base volume and needs no valuation.
pub(crate) fn mirror_submitted(
    account: &mut PaperAccount,
    txid: &TxId,
    order: &OrderRequest,
    valuation: Option<Decimal>,
) {
    // Parsed here, not by the caller: the whole account places orders on pairs
    // the ledger cannot read, and the venue's acceptance must still stand.
    let pair: VenuePair = match order.pair.parse() {
        Ok(pair) => pair,
        Err(err) => {
            tracing::warn!(%txid, %err, "venue order accepted but not mirrorable");
            return;
        }
    };
    let order = PaperOrder::observed(
        txid.into(),
        order.side,
        &pair,
        order.order_type.into(),
        order.volume,
        valuation,
        Utc::now(),
    );
    let records = account.stamp(vec![AccountEvent::OrderSubmitted { order }]);
    account.audit(&records);
}

/// Books a plain cancel; a txid the mirror never saw is reconciliation's.
/// Master journal only: its session healer folds executions by trade id, so a
/// per-txid fold as well would book one execution twice under two id schemes.
pub(crate) fn mirror_cancelled(account: &mut PaperAccount, txid: &TxId) -> Result<()> {
    let order = match account.state()?.decide_cancel(&txid.into()) {
        Ok(order) => order,
        Err(SpotError::OrderNotFound { .. }) => {
            tracing::warn!(
                %txid,
                "cancel accepted for an order the mirror never saw; left to reconciliation"
            );
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    let records = account.stamp(vec![AccountEvent::OrderCancelled { order }]);
    account.audit(&records);
    Ok(())
}

/// Fold the venue's verdict on this journal's open orders back into it.
///
/// The mirror records only what the CLI itself did, so an order that filled,
/// expired, or was cancelled by another tool stays open here forever. That is
/// what makes an unreconciled live journal report a stale balance, a P&L of
/// zero, and open orders that no longer exist. `QueryOrders` is the repair:
/// it names the terminal state of every txid the mirror still believes open,
/// and its aggregate execution. [`Heal::order_outcome`] selects the journal
/// event for each verdict.
pub(crate) async fn reconcile_open_orders(
    account: &mut PaperAccount,
    heal: Heal,
    ctx: &AppContext,
) -> Result<Reconciliation> {
    let open: Vec<PaperOrder> = account.state()?.open_orders().to_vec();
    let mut unfolded = UnfoldedFills::default();
    if open.is_empty() {
        return Ok(Reconciliation {
            complete: true,
            unfolded,
        });
    }

    let txids: Vec<TxId> = open.iter().map(|order| TxId::from(&order.id)).collect();
    let verdicts = ctx.venues.spot().account().orders_by_txid(&txids).await;
    // A read must not fail because the venue is unreachable; the caller
    // discloses the gap instead.
    for err in &verdicts.failures {
        tracing::warn!(%err, "could not reconcile open orders against the venue");
    }
    let mut complete = verdicts.failures.is_empty();
    let mut outcomes = Vec::new();
    for (order, txid) in open.iter().zip(&txids) {
        if verdicts.unread.contains(txid) {
            unfolded.record_unanswered(order);
            continue;
        }
        let Some(state) = verdicts.answered.get(txid) else {
            tracing::warn!(txid = %order.id, "venue returned missing or invalid state for a mirrored order");
            complete = false;
            unfolded.record_unanswered(order);
            continue;
        };
        match heal.order_outcome(order, state) {
            Some(outcome) => outcomes.push(outcome),
            None => unfolded.record(order, state),
        }
    }

    if !outcomes.is_empty() {
        // Each outcome is stamped at the venue's close instant, not the fold's
        // wall clock: a late reconciliation must not render a fill at command
        // time on the timeline (window membership itself stays positional).
        let records: Vec<_> = outcomes
            .into_iter()
            .flat_map(|VenueOutcome { event, closed_at }| account.stamp_at(vec![event], closed_at))
            .collect();
        account.append(&records)?;
    }
    Ok(Reconciliation { complete, unfolded })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support;
    use rust_decimal_macros::dec;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    fn ctx(api_url: Option<String>, with_creds: bool) -> AppContext {
        let config = test_support::venue_config(
            api_url,
            with_creds.then(|| test_support::test_key("test-api-key")),
        );
        test_support::venue_ctx_with(config)
    }

    fn account_ledger(root: &Path) -> Ledger {
        Ledger::resolve(root, None).unwrap()
    }

    async fn balance_venue() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": { "ZUSD": "1000.00", "XXBT": "0.5" }
            })))
            .mount(&server)
            .await;
        server
    }

    /// A BTC/USD limit buy as the venue accepted it.
    fn limit_buy(volume: Decimal) -> OrderRequest {
        OrderRequest::new("BTC/USD", volume, kraken_core::OrderSide::Buy)
            .order_type(kraken_types::trade::OrderType::Limit)
    }

    fn journal_events(journal: &std::path::Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(journal)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn attach_anchors_a_fresh_journal_with_the_venue_snapshot() {
        let server = balance_venue().await;
        let dir = tempfile::tempdir().unwrap();
        let ledger = account_ledger(dir.path());
        let ctx = ctx(Some(server.uri()), true);
        drop(open_mirror(&ledger, &ctx).await.unwrap());
        let events = journal_events(&ledger.journal());
        assert_eq!(events[0]["event"], "attached");
        assert_eq!(events[0]["complete"], true);
        // Anchored under the modern asset code, not the venue's legacy one:
        // every fill event spells it this way, so one spelling per asset.
        assert_eq!(events[0]["balances"]["USD"], "1000.00");
        assert_eq!(events[0]["balances"]["BTC"], "0.5");
        assert!(events[0]["balances"].get("ZUSD").is_none());
    }

    /// A live workspace owns a slice of the account: its journal must never
    /// be anchored with the whole account's balances, even when it is found
    /// empty.
    #[tokio::test]
    async fn a_live_workspaces_fresh_journal_is_never_anchored_with_the_account() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [], "result": { "ZUSD": "1000.00" }
            })))
            .expect(0)
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        let manifest = kraken_workspace::Workspaces::new(root.path())
            .create(
                kraken_workspace::CreateSpec {
                    name: "prod".parse().unwrap(),
                    capital: dec!(100),
                    currency: "USD".into(),
                    mode: WorkspaceMode::Live,
                    fees: kraken_paper::spot::FeeRates::DEFAULT,
                    slippage_rate: dec!(0),
                    allowed_pairs: None,
                },
                kraken_paper::spot::account::Origin::Cli,
            )
            .unwrap();
        let ledger: Ledger = WorkspaceLedger::new(root.path(), manifest).unwrap().into();
        std::fs::write(ledger.journal(), "").unwrap();

        let mirror = open_mirror(&ledger, &ctx(Some(server.uri()), true))
            .await
            .unwrap();

        assert!(!mirror.is_initialized());
    }

    /// The venue omits what the account holds none of, so absence must read as
    /// zero. Conflating it with an unreadable balance downgrades an
    /// over-allocated workspace to `unverified`, which still permits spending.
    #[tokio::test]
    async fn an_asset_absent_from_the_venue_map_is_zero_not_unknown() {
        let server = balance_venue().await;
        let ctx = ctx(Some(server.uri()), true);
        assert_eq!(account_balance(&ctx, "USD").await, Some(dec!(1000.00)));
        assert_eq!(account_balance(&ctx, "SOL").await, Some(dec!(0)));
    }

    /// A signed venue that answers `Balance` with an error, at once: a 5xx or
    /// a closed port would be retried for seconds.
    async fn unreadable_balance_venue() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": ["EService:Unavailable"]
            })))
            .mount(&server)
            .await;
        server
    }

    /// Only an unreadable venue is unknown.
    #[tokio::test]
    async fn an_unreadable_venue_leaves_the_balance_unknown() {
        let server = unreadable_balance_venue().await;
        let ctx = ctx(Some(server.uri()), true);
        assert_eq!(account_balance(&ctx, "USD").await, None);
    }

    #[tokio::test]
    async fn attach_without_a_readable_venue_discloses_an_incomplete_anchor() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = account_ledger(dir.path());
        let server = unreadable_balance_venue().await;
        let ctx = ctx(Some(server.uri()), true);
        drop(open_mirror(&ledger, &ctx).await.unwrap());
        let events = journal_events(&ledger.journal());
        assert_eq!(events[0]["event"], "attached");
        assert_eq!(events[0]["complete"], false);
    }

    #[tokio::test]
    async fn reopening_the_mirror_never_reanchors() {
        let server = balance_venue().await;
        let dir = tempfile::tempdir().unwrap();
        let ledger = account_ledger(dir.path());
        let ctx = ctx(Some(server.uri()), true);
        drop(open_mirror(&ledger, &ctx).await.unwrap());
        drop(open_mirror(&ledger, &ctx).await.unwrap());
        let attaches = journal_events(&ledger.journal())
            .iter()
            .filter(|e| e["event"] == "attached")
            .count();
        assert_eq!(attaches, 1, "one anchor per journal lifetime");
    }

    /// Kraken's cap on txids per `QueryOrders` request.
    const QUERY_ORDERS_BATCH: usize = 50;

    /// Regression: one failed `QueryOrders` chunk discarded what the others
    /// answered. Only the orders of the failed chunk count all they can buy.
    #[tokio::test]
    async fn a_failed_query_chunk_widens_only_its_own_orders() {
        use wiremock::matchers::body_string_contains;
        let server = balance_venue().await;
        let txid = |n: usize| format!("OCHUNK-{n:05}-AAAAAA");
        let silent = txid(QUERY_ORDERS_BATCH);
        Mock::given(method("POST"))
            .and(path("/0/private/QueryOrders"))
            .and(body_string_contains(silent.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": ["EGeneral:Internal error"]
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        let answered: serde_json::Map<_, _> = (0..QUERY_ORDERS_BATCH)
            .map(|n| {
                let row = test_support::order_row(json!({
                    "status": "open", "vol": "1", "vol_exec": "0",
                    "cost": "0", "fee": "0", "price": "0"
                }));
                (txid(n), row)
            })
            .collect();
        test_support::mount_query_orders(&server, answered.into()).await;
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(Some(server.uri()), true);
        let mut account = open_mirror(&account_ledger(dir.path()), &ctx)
            .await
            .unwrap();
        for n in 0..=QUERY_ORDERS_BATCH {
            let volume = if n == QUERY_ORDERS_BATCH {
                dec!(0.001)
            } else {
                dec!(1)
            };
            mirror_submitted(
                &mut account,
                &TxId::new(txid(n)),
                &limit_buy(volume),
                Some(dec!(1)),
            );
        }

        let fold = reconcile_open_orders(&mut account, Heal::TxidFold, &ctx)
            .await
            .unwrap();

        assert!(!fold.complete);
        let open = &account.state().unwrap().open_orders();
        assert_eq!(open.len(), QUERY_ORDERS_BATCH + 1);
        assert_eq!(fold.unfolded.of("BTC", open), dec!(0.001));
    }

    #[tokio::test]
    async fn an_invalid_executed_volume_leaves_only_that_order_unanswered() {
        let server = balance_venue().await;
        test_support::mount_query_orders(
            &server,
            json!({
                "OBAD": test_support::order_row(json!({"status":"closed","vol_exec":"-0.1"})),
                "OGOOD": test_support::order_row(json!({"status":"canceled","vol_exec":"0"})),
            }),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(Some(server.uri()), true);
        let mut account = open_mirror(&account_ledger(dir.path()), &ctx)
            .await
            .unwrap();
        for id in ["OBAD", "OGOOD"] {
            mirror_submitted(
                &mut account,
                &TxId::new(id),
                &limit_buy(dec!(1)),
                Some(dec!(2)),
            );
        }

        let fold = reconcile_open_orders(&mut account, Heal::TxidFold, &ctx)
            .await
            .unwrap();
        assert!(!fold.complete);
        let state = account.state().unwrap();
        let open = state.open_orders();
        assert_eq!(
            open.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            ["OBAD"]
        );
        let cancelled = state
            .cancelled_orders()
            .iter()
            .map(|o| o.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(cancelled, ["OGOOD"]);
        assert_eq!(state.reserved("USD"), dec!(2));
        assert_eq!(fold.unfolded.of("BTC", open), dec!(1));
    }

    #[tokio::test]
    async fn mirror_cancelled_closes_a_known_order_and_skips_an_unknown_txid() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = account_ledger(dir.path());
        let ctx = ctx(None, false);
        let mut account = open_mirror(&ledger, &ctx).await.unwrap();
        mirror_submitted(
            &mut account,
            &TxId::new("OTXID-KNOWN-000001"),
            &limit_buy(dec!(0.01)),
            Some(dec!(100)),
        );
        mirror_cancelled(&mut account, &TxId::new("OTXID-NEVER-SEEN00")).unwrap();
        mirror_cancelled(&mut account, &TxId::new("OTXID-KNOWN-000001")).unwrap();
        let events = journal_events(&ledger.journal());
        let cancelled: Vec<_> = events
            .iter()
            .filter(|e| e["event"] == "order_cancelled")
            .collect();
        assert_eq!(cancelled.len(), 1, "unknown txid left to reconciliation");
        assert_eq!(cancelled[0]["order"]["id"], "OTXID-KNOWN-000001");
    }

    /// Regression: an unreadable mirror read as "an order the mirror never
    /// saw".
    #[tokio::test]
    async fn mirror_cancelled_surfaces_an_unreadable_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = PaperAccount::open_at(
            dir.path().join("journal.jsonl"),
            kraken_paper::spot::account::Origin::Cli,
        )
        .unwrap();

        let err = mirror_cancelled(&mut account, &TxId::new("OTXID-KNOWN-000001")).unwrap_err();

        assert!(err.to_string().contains("not initialized"), "{err}");
    }
}
