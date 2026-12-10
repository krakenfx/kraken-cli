//! Private account data commands.

use super::Execute;
use crate::{cli::AppContext, errors::Result, output::CommandOutput};
use kraken_contract::{
    account::{
        AccountCommand, Balance, ClosedOrders, CreditLines, ExportDelete, ExportReport,
        ExportRetrieve, ExportStatus, ExtendedBalance, Fees, Ledgers, OpenOrders, OrderbookL3,
        Positions, QueryLedgers, QueryOrders, QueryTrades, TradeBalance, TradesHistory, Volume,
    },
    tool::{Classified, long_flag},
    value_types::{RebaseOpts, TimeFormat, TimeOptions},
};
use kraken_workspace::Ledger;
use std::path::PathBuf;

/// A workspace's balances are its ledger's, which has nothing to rebase.
fn ensure_balance_plain(
    args: &Balance,
    manifest: &kraken_workspace::WorkspaceManifest,
) -> Result<()> {
    let Balance {
        hide_zero: _,
        rebase: RebaseOpts { rebase_multiplier },
    } = args;
    ensure_no_venue_only_flags::<Balance>(
        &[("rebase_multiplier", rebase_multiplier.is_some())],
        manifest,
    )
}

/// Venue-only filters have no paper meaning; refuse rather than ignore.
/// Destructured whole, so a new filter fails to compile until classified here.
fn ensure_open_orders_plain(
    args: &OpenOrders,
    manifest: &kraken_workspace::WorkspaceManifest,
) -> Result<()> {
    let OpenOrders {
        timestamps: TimeOptions { time_format },
        trades,
        userref,
        cl_ord_id,
        rebase: RebaseOpts { rebase_multiplier },
    } = args;
    ensure_no_venue_only_flags::<OpenOrders>(
        &[
            ("trades", *trades),
            ("userref", userref.is_some()),
            ("cl_ord_id", cl_ord_id.is_some()),
            ("rebase_multiplier", rebase_multiplier.is_some()),
        ],
        manifest,
    )?;
    ensure_workspace_time_format::<OpenOrders>(*time_format, manifest)
}

/// Destructured whole, like [`ensure_open_orders_plain`].
fn ensure_trades_history_plain(
    args: &TradesHistory,
    manifest: &kraken_workspace::WorkspaceManifest,
) -> Result<()> {
    let TradesHistory {
        timestamps: TimeOptions { time_format },
        trade_type,
        trades,
        consolidate_taker,
        ledgers,
        page,
        rebase: RebaseOpts { rebase_multiplier },
    } = args;
    ensure_no_venue_only_flags::<TradesHistory>(
        &[
            ("trade_type", trade_type.is_some()),
            ("trades", *trades),
            ("consolidate_taker", *consolidate_taker),
            ("ledgers", *ledgers),
            // Any window or offset, named by the flag that opens one.
            ("start", page.is_bounded()),
            ("rebase_multiplier", rebase_multiplier.is_some()),
        ],
        manifest,
    )?;
    ensure_workspace_time_format::<TradesHistory>(*time_format, manifest)
}

fn ensure_workspace_time_format<T: Classified>(
    format: TimeFormat,
    manifest: &kraken_workspace::WorkspaceManifest,
) -> Result<()> {
    match format {
        TimeFormat::Unix => Ok(()),
        TimeFormat::Iso8601 => Err(crate::errors::KrakenError::Validation(format!(
            "{} --time-format iso8601 is unavailable in workspace '{}'. Omit --time-format \
             (time_format in MCP) to read the journal's UTC timestamps.",
            T::PATH,
            manifest.name,
        ))),
    }
}

/// Refuses the first argument `given` sets, keyed by its clap id.
fn ensure_no_venue_only_flags<T: Classified>(
    given: &[(&str, bool)],
    manifest: &kraken_workspace::WorkspaceManifest,
) -> Result<()> {
    if let Some((id, _)) = given.iter().find(|(_, on)| *on) {
        return Err(manifest
            .unsupported(format!("{} {}", T::PATH, long_flag::<T>(id)))
            .into());
    }
    Ok(())
}

impl Execute for Balance {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match ctx.ledger()? {
            Ledger::Simulated(workspace) | Ledger::Allocation(workspace) => {
                ensure_balance_plain(&self, workspace.manifest())?;
                kraken_contract::paper::Balance {
                    name: Some(workspace.name().to_string()),
                    hide_zero: self.hide_zero,
                }
                .execute(ctx)
                .await
            }
            Ledger::Account(_) => {
                let hide_zero = self.hide_zero;
                let balances = ctx.venues.spot().account().balance(self).await?;
                let balances = if hide_zero {
                    balances.without_zero()
                } else {
                    balances
                };
                CommandOutput::own_table(&balances)
            }
        }
    }
}

impl Execute for ExtendedBalance {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().account().extended_balance().await?)
    }
}

impl Execute for OrderbookL3 {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let book = ctx.venues.spot().account().orderbook_l3(self).await?;
        match ctx.front_end {
            kraken_attribution::FrontEnd::Mcp(_) => {
                CommandOutput::own_table(&kraken_types::level3::Book::from(book))
            }
            kraken_attribution::FrontEnd::Cli | kraken_attribution::FrontEnd::Shell => {
                CommandOutput::own_table(&book)
            }
        }
    }
}

impl Execute for CreditLines {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().account().credit_lines(self).await?)
    }
}

impl Execute for TradeBalance {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().account().trade_balance(self).await?)
    }
}

impl Execute for OpenOrders {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match ctx.ledger()? {
            Ledger::Simulated(workspace) | Ledger::Allocation(workspace) => {
                ensure_open_orders_plain(&self, workspace.manifest())?;
                let read = super::journal_mirror::WorkspaceRead::prepare(ctx, workspace).await?;
                let mut out =
                    super::paper::orders_on_workspace(ctx, workspace, read.fill_source()).await?;
                read.stamp_workspace(&mut out, workspace);
                Ok(out)
            }
            Ledger::Account(_) => CommandOutput::timed_table(
                self.timestamps.time_format,
                &ctx.venues.spot().account().open_orders(self).await?,
            ),
        }
    }
}

impl Execute for ClosedOrders {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_table(
            self.timestamps.time_format,
            &ctx.venues.spot().account().closed_orders(self).await?,
        )
    }
}

impl Execute for QueryOrders {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_table(
            self.timestamps.time_format,
            &ctx.venues.spot().account().query_orders(self).await?,
        )
    }
}

impl Execute for TradesHistory {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match ctx.ledger()? {
            Ledger::Simulated(workspace) | Ledger::Allocation(workspace) => {
                ensure_trades_history_plain(&self, workspace.manifest())?;
                let read = super::journal_mirror::WorkspaceRead::prepare(ctx, workspace).await?;
                let mut out =
                    super::paper::history_on_workspace(ctx, workspace, read.fill_source()).await?;
                read.stamp_workspace(&mut out, workspace);
                Ok(out)
            }
            Ledger::Account(_) => CommandOutput::timed_table(
                self.timestamps.time_format,
                &ctx.venues.spot().account().trades_history(self).await?,
            ),
        }
    }
}

impl Execute for QueryTrades {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_table(
            self.timestamps.time_format,
            &ctx.venues.spot().account().query_trades(self).await?,
        )
    }
}

impl Execute for Positions {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_fields(
            self.timestamps.time_format,
            &ctx.venues.spot().account().positions(self).await?,
        )
    }
}

impl Execute for Ledgers {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_fields(
            self.timestamps.time_format,
            &ctx.venues.spot().account().ledgers(self).await?,
        )
    }
}

impl Execute for QueryLedgers {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_fields(
            self.timestamps.time_format,
            &ctx.venues.spot().account().query_ledgers(self).await?,
        )
    }
}

impl Execute for Volume {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().account().volume(self).await?)
    }
}

impl Execute for kraken_contract::account::FeeCommand {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        match self.action {
            Some(kraken_contract::account::FeeAction::Paid(args)) => {
                let selection = args.try_into()?;
                if let Some(workspace) = ctx.ledger()?.workspace() {
                    return Err(crate::errors::KrakenError::Validation(format!(
                        "fees paid reads the whole Spot account; select --workspace default to \
                         leave workspace '{}'",
                        workspace.name()
                    )));
                }
                CommandOutput::own_table(&ctx.venues.spot().account().fees_paid(selection).await?)
            }
            None => self.quote.execute(ctx).await,
        }
    }
}

impl Execute for Fees {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        use kraken_contract::account::FeesRequest;
        let account = ctx.venues.spot().account();
        let report = match FeesRequest::try_from(self)? {
            FeesRequest::Rates(pairs) => account.fee_rates(pairs).await?,
            FeesRequest::Spend {
                pair,
                budget,
                price,
            } => {
                return super::order::spend::preview(ctx, pair, budget, price).await;
            }
            FeesRequest::Order {
                pair,
                side,
                volume,
                price,
                fee_currency,
            } => {
                let order = kraken_fees::CostRequest {
                    side,
                    volume: volume.into(),
                    limit: price.map(Into::into),
                    fee_in: fee_currency.unwrap_or(kraken_core::FeePreference::Quote),
                    execution: kraken_fees::Execution::Any,
                };
                let (report, cost) = account.priced(pair, order).await?;
                report.with_cost(cost)
            }
        };
        CommandOutput::own_table(&report)
    }
}

impl Execute for ExportReport {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().account().export_report(self).await?)
    }
}

impl Execute for ExportStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().account().export_status(self).await?)
    }
}

impl Execute for ExportRetrieve {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Self {
            report_id,
            output_file,
        } = self;
        let bytes = ctx
            .venues
            .spot()
            .account()
            .export_archive(report_id.clone())
            .await?;

        let dest =
            output_file.unwrap_or_else(|| PathBuf::from(format!("kraken_export_{report_id}.zip")));

        std::fs::write(&dest, &bytes)?;

        let meta = serde_json::json!({
            "report_id": report_id,
            "file": dest.display().to_string(),
            "size_bytes": bytes.len(),
        });
        Ok(CommandOutput::key_value(
            vec![
                ("Report ID".into(), report_id),
                ("File".into(), dest.display().to_string()),
                ("Size".into(), format!("{} bytes", bytes.len())),
            ],
            meta,
        ))
    }
}

impl Execute for ExportDelete {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.spot().account().export_delete(self).await?)
    }
}

delegate_execute!(AccountCommand {
    Balance,
    ExtendedBalance,
    OrderbookL3,
    CreditLines,
    TradeBalance,
    OpenOrders,
    ClosedOrders,
    QueryOrders,
    TradesHistory,
    QueryTrades,
    Positions,
    Ledgers,
    QueryLedgers,
    Volume,
    Fees,
    ExportReport,
    ExportStatus,
    ExportRetrieve,
    ExportDelete
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{
        Command, Execute,
        test_support::{paper_manifest, parse},
    };

    #[tokio::test]
    async fn balance_filters_exact_zero_in_both_master_account_projections() {
        use crate::commands::test_support::{admitted_at, venue_ctx};
        use rust_decimal_macros::dec;
        use serde_json::json;
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };

        let server = MockServer::start().await;
        let root = tempfile::tempdir().unwrap();
        let ctx = admitted_at(&venue_ctx(server.uri(), "test-key"), root.path(), None);
        Mock::given(method("POST"))
            .and(path("/0/private/Balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": {
                    "ZUSD": "0.0000",
                    "XXBT": "-0.00",
                    "XETH": "0.0000000000000000000000000001",
                    "DOGE": "-0.0001"
                }
            })))
            .expect(2)
            .mount(&server)
            .await;

        let default = parse(&["balance"]).execute(&ctx).await.unwrap();
        let filtered = parse(&["balance", "--hide-zero"])
            .execute(&ctx)
            .await
            .unwrap();

        assert_eq!(default.data["USD"], json!(dec!(0.0000)));
        assert!(
            default.data["BTC"]
                .to_string()
                .parse::<rust_decimal::Decimal>()
                .unwrap()
                .is_zero()
        );
        assert_eq!(
            filtered.data,
            json!({"ETH": dec!(0.0000000000000000000000000001), "DOGE": dec!(-0.0001)})
        );
        assert_eq!(default.headers, filtered.headers);
        assert_eq!(default.rows.len(), 4);
        assert_eq!(
            filtered.rows,
            [
                ["DOGE", "-0.0001"],
                ["ETH", "0.0000000000000000000000000001"]
            ]
        );
    }

    #[tokio::test]
    async fn balance_filters_named_ledgers_without_hiding_holds_or_live_backing() {
        use crate::commands::test_support::{admitted_at, mount_balance, venue_ctx};
        use kraken_core::OrderSide;
        use kraken_paper::spot::{
            AccountEvent, PaperOrder, PaperOrderType, VenueSnapshot,
            account::{Origin, PaperAccount},
        };
        use kraken_workspace::{CreateSpec, WorkspaceMode, Workspaces};
        use rust_decimal_macros::dec;
        use serde_json::json;

        let server = wiremock::MockServer::start().await;
        mount_balance(&server, "1000").await;
        let root = tempfile::tempdir().unwrap();
        let venue = venue_ctx(server.uri(), "test-key");
        let workspaces = Workspaces::new(root.path());
        for (mode, name) in [(WorkspaceMode::Paper, "sim"), (WorkspaceMode::Live, "prod")] {
            let scope: kraken_workspace::WorkspaceName = name.parse().unwrap();
            workspaces
                .create(
                    CreateSpec {
                        name: scope.clone(),
                        capital: dec!(1000),
                        currency: "USD".into(),
                        mode,
                        fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                        slippage_rate: dec!(0),
                        allowed_pairs: None,
                    },
                    Origin::Cli,
                )
                .unwrap();
            let mut account =
                PaperAccount::open_at(workspaces.journal_path(&scope), Origin::Cli).unwrap();
            let mut fixtures = vec![AccountEvent::Reconciled(VenueSnapshot {
                balances: [
                    ("USD".into(), dec!(1000)),
                    ("BTC".into(), dec!(0.0000)),
                    ("DOGE".into(), dec!(0.0000000000000000000000000001)),
                    ("ETH".into(), dec!(1)),
                ]
                .into(),
                complete: true,
                anchor: None,
            })];
            if mode == WorkspaceMode::Paper {
                fixtures.push(AccountEvent::OrderSubmitted {
                    order: PaperOrder::observed(
                        "PAPER-1".into(),
                        OrderSide::Sell,
                        &"ETH/USD".parse().unwrap(),
                        PaperOrderType::Limit,
                        dec!(1),
                        Some(dec!(100)),
                        chrono::Utc::now(),
                    ),
                });
            }
            account.append(&account.stamp(fixtures)).unwrap();
            drop(account);

            let ctx = admitted_at(&venue, root.path(), Some(name));
            let default = parse(&["balance"]).execute(&ctx).await.unwrap();
            let filtered = parse(&["balance", "--hide-zero"])
                .execute(&ctx)
                .await
                .unwrap();
            let mut expected = default.data.clone();
            let removed = expected["balances"].as_object_mut().unwrap().remove("BTC");
            assert_eq!(removed.unwrap()["total"], json!("0.0000"));
            assert_eq!(filtered.data, expected);
            assert_eq!(filtered.data["mode"], json!(mode));
            let expected_rows: Vec<_> = default
                .rows
                .iter()
                .filter(|row| row[0] != "BTC")
                .cloned()
                .collect();
            assert_eq!(filtered.rows, expected_rows);
            assert_eq!(filtered.headers, default.headers);
            assert_eq!(
                filtered.data["balances"]["DOGE"]["total"],
                "0.0000000000000000000000000001"
            );
            if mode == WorkspaceMode::Paper {
                assert_eq!(filtered.data["balances"]["ETH"]["available"], "0");
                assert_eq!(filtered.data["balances"]["ETH"]["reserved"], "1");
            } else {
                assert!(filtered.data.get("backing").is_some());
            }
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn fees_paid_refuses_a_named_workspace_before_reading_the_account() {
        use crate::commands::test_support::{admitted_at, venue_ctx};

        let server = wiremock::MockServer::start().await;
        let root = tempfile::tempdir().unwrap();
        let venue = venue_ctx(server.uri(), "test-key");
        let account = admitted_at(&venue, root.path(), None);
        parse(&["paper", "init", "sandbox", "--fee-rate", "0"])
            .execute(&account)
            .await
            .unwrap();
        let ctx = admitted_at(&venue, root.path(), Some("sandbox"));

        let err = parse(&["fees", "paid", "--start", "10", "--end", "20"])
            .execute(&ctx)
            .await
            .unwrap_err();

        assert!(
            matches!(err, crate::errors::KrakenError::Validation(message)
            if message.contains("'sandbox'") && message.contains("--workspace default"))
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// A workspace's balances are its ledger's, which has nothing to rebase,
    /// so the flag is refused like every other venue-only filter.
    #[tokio::test]
    async fn a_rebased_balance_is_refused_in_a_workspace() {
        use crate::commands::test_support::{admitted_at, offline_ctx};
        let root = tempfile::tempdir().unwrap();
        kraken_workspace::Workspaces::new(root.path())
            .create(
                kraken_workspace::CreateSpec {
                    name: "sandbox".parse().unwrap(),
                    capital: rust_decimal::Decimal::from(10_000),
                    currency: "USD".into(),
                    mode: kraken_workspace::WorkspaceMode::Paper,
                    fees: kraken_paper::spot::FeeRates::flat(kraken_paper::Rate::ZERO),
                    slippage_rate: rust_decimal::Decimal::ZERO,
                    allowed_pairs: None,
                },
                kraken_paper::spot::account::Origin::Cli,
            )
            .unwrap();
        let ctx = admitted_at(&offline_ctx(None, None), root.path(), Some("sandbox"));

        let err = parse(&["balance", "--hide-zero", "--rebase-multiplier", "base"])
            .execute(&ctx)
            .await
            .unwrap_err();

        assert_eq!(
            err.to_string(),
            "Validation error: balance --rebase-multiplier has no paper equivalent; workspace \
             'sandbox' is mode paper. Promote the workspace (kraken workspace promote) or unset \
             KRAKEN_WORKSPACE to use the real account."
        );
    }

    /// The refusal names the flag as typed, where it differs from the field
    /// (`--type` for `trade_type`) and for every venue-only filter.
    #[test]
    fn a_venue_only_filter_is_refused_by_the_flag_the_user_typed() {
        let workspace = paper_manifest();
        for (argv, flag) in [
            (&["open-orders", "--trades"][..], "open-orders --trades"),
            (&["open-orders", "--userref", "7"], "open-orders --userref"),
            (
                &["open-orders", "--cl-ord-id", "a"],
                "open-orders --cl-ord-id",
            ),
            (
                &["open-orders", "--rebase-multiplier", "base"],
                "open-orders --rebase-multiplier",
            ),
            (
                &["trades-history", "--type", "all"],
                "trades-history --type",
            ),
            (&["trades-history", "--trades"], "trades-history --trades"),
            (
                &["trades-history", "--consolidate-taker"],
                "trades-history --consolidate-taker",
            ),
            (&["trades-history", "--ledgers"], "trades-history --ledgers"),
            (
                &["trades-history", "--offset", "5"],
                "trades-history --start",
            ),
            (
                &["trades-history", "--rebase-multiplier", "base"],
                "trades-history --rebase-multiplier",
            ),
        ] {
            let refused = match parse(argv) {
                Command::Account(AccountCommand::OpenOrders(args)) => {
                    ensure_open_orders_plain(&args, &workspace)
                }
                Command::Account(AccountCommand::TradesHistory(args)) => {
                    ensure_trades_history_plain(&args, &workspace)
                }
                other => panic!("{argv:?} parsed as {other:?}"),
            };
            let Err(err) = refused else {
                panic!("{argv:?} passed in a workspace");
            };
            assert!(
                err.to_string()
                    .contains(&format!("{flag} has no paper equivalent")),
                "{argv:?}: {err}"
            );
        }
    }

    /// Live omits `count` on request and paper history has none, so a paper
    /// workspace accepts `--without-count`.
    #[test]
    fn a_paper_trade_history_honours_without_count() {
        let Command::Account(AccountCommand::TradesHistory(args)) =
            parse(&["trades-history", "--without-count"])
        else {
            panic!("trades-history parses as itself");
        };
        ensure_trades_history_plain(&args, &paper_manifest()).unwrap();
    }

    #[tokio::test]
    async fn a_workspace_iso_read_points_to_native_journal_times() {
        use crate::commands::test_support::{admitted_at, offline_ctx};

        let root = tempfile::tempdir().unwrap();
        let account = admitted_at(&offline_ctx(None, None), root.path(), None);
        parse(&["paper", "init", "sandbox", "--fee-rate", "0"])
            .execute(&account)
            .await
            .unwrap();
        let workspace = admitted_at(&account, root.path(), Some("sandbox"));
        for command in ["open-orders", "trades-history"] {
            let error = parse(&[command, "--time-format", "iso8601"])
                .execute(&workspace)
                .await
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "Validation error: {command} --time-format iso8601 is unavailable in \
                     workspace 'sandbox'. Omit --time-format (time_format in MCP) to read the \
                     journal's UTC timestamps."
                )
            );
        }
    }
}
