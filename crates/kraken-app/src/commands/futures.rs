//! Futures commands: public market data, private trading, and account
//! management.

use super::{Confirmation, Execute};
use crate::{cli::AppContext, errors::Result, output::CommandOutput};
use kraken_contract::futures::{
    Accounts, AssignmentPrograms, BatchOrder, Buy, Cancel, CancelAfter, CancelAll, EditOrder,
    FeeScheduleVolumes, Feeschedules, Fills, FuturesCommand, FuturesMarketCommand,
    FuturesOrderDirection, FuturesTradingCommand, HistoricalFundingRates, History,
    HistoryAccountLogCsv, HistoryExecutions, HistoryOrders, HistoryTriggers, InstrumentStatus,
    Instruments, Leverage, Notifications, OpenOrders, OrderRef, OrderStatus, Orderbook,
    PnlPreferences, Positions, Sell, SetLeverage, SetPnlPreference, SetSubaccountStatus,
    SubaccountStatus, Subaccounts, Ticker, Tickers, TradingInstruments, Transfer, Transfers,
    UnwindQueue, WalletTransfer,
};
use kraken_core::OrderSide;

impl Execute for Instruments {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().market().instruments().await?)
    }
}

impl Execute for Tickers {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().market().tickers().await?)
    }
}

impl Execute for Ticker {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().market().ticker(self.symbol).await?)
    }
}

impl Execute for Orderbook {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().market().orderbook(self.symbol).await?)
    }
}

impl Execute for History {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().market().history(self).await?)
    }
}

impl Execute for Feeschedules {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().market().fee_schedules().await?)
    }
}

impl Execute for InstrumentStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let market = ctx.venues.futures().market();
        match self.symbol {
            Some(symbol) => CommandOutput::field_table(&market.instrument_status(symbol).await?),
            None => CommandOutput::field_table(&market.instrument_statuses().await?),
        }
    }
}

impl Execute for HistoricalFundingRates {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(
            &ctx.venues
                .futures()
                .market()
                .funding_rates(self.symbol)
                .await?,
        )
    }
}

impl Execute for TradingInstruments {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(
            &ctx.venues
                .futures()
                .account()
                .trading_instruments(self)
                .await?,
        )
    }
}

impl Execute for Accounts {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().accounts().await?)
    }
}

impl Execute for OpenOrders {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().open_orders().await?)
    }
}

impl Execute for OrderStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().order_status(self).await?)
    }
}

impl Execute for EditOrder {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().trade().order_amend(self).await?)
    }
}

impl Execute for Cancel {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let order = OrderRef::try_from(self)?;
        CommandOutput::field_table(&ctx.venues.futures().trade().cancel(order).await?)
    }
}

impl Execute for CancelAll {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().trade().cancel_all(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        Ok(Some(Confirmation::new("Cancel ALL open futures orders?")))
    }
}

impl Execute for CancelAfter {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(
            &ctx.venues
                .futures()
                .trade()
                .cancel_all_orders_after(self)
                .await?,
        )
    }
}

impl Execute for BatchOrder {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let batch = ctx.local_files.json_argument(self.orders_json).await?;
        CommandOutput::field_table(&ctx.venues.futures().trade().order_batch(&batch).await?)
    }
}

impl Execute for Positions {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().positions().await?)
    }
}

impl Execute for Fills {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().fills(self).await?)
    }
}

impl Execute for Leverage {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().leverage(self).await?)
    }
}

impl Execute for SetLeverage {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().account().set_leverage(self).await?)
    }
}

impl Execute for PnlPreferences {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().pnl_preferences().await?)
    }
}

impl Execute for SetPnlPreference {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(
            &ctx.venues
                .futures()
                .account()
                .set_pnl_preference(self)
                .await?,
        )
    }
}

impl Execute for Notifications {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().notifications().await?)
    }
}

impl Execute for HistoryExecutions {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().account().executions(self).await?)
    }
}

impl Execute for HistoryOrders {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().account().order_events(self).await?)
    }
}

impl Execute for HistoryTriggers {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().account().trigger_events(self).await?)
    }
}

impl Execute for HistoryAccountLogCsv {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().account_log(self).await?)
    }
}

impl Execute for Transfers {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().funding().transfers().await?)
    }
}

impl Execute for Transfer {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(
            &ctx.venues
                .futures()
                .funding()
                .withdraw_to_spot(self)
                .await?,
        )
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        let Self { amount, currency } = self;
        Ok(Some(Confirmation::new(format!(
            "Transfer {amount} {currency} between spot and futures wallets?"
        ))))
    }
}

impl Execute for UnwindQueue {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().account().unwind_queue().await?)
    }
}

impl Execute for AssignmentPrograms {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().account().assignment_programs().await?)
    }
}

impl Execute for FeeScheduleVolumes {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(
            &ctx.venues
                .futures()
                .account()
                .fee_schedule_volumes()
                .await?,
        )
    }
}

impl Execute for Subaccounts {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.futures().subaccounts().list().await?)
    }
}

impl Execute for SubaccountStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().subaccounts().status(self).await?)
    }
}

impl Execute for SetSubaccountStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().subaccounts().set_status(self).await?)
    }
}

impl Execute for WalletTransfer {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::field_table(&ctx.venues.futures().funding().wallet_transfer(self).await?)
    }

    fn confirmation(&self, _ctx: &AppContext) -> Result<Option<Confirmation>> {
        let Self {
            from_account,
            to_account,
            unit,
            amount,
        } = self;
        Ok(Some(Confirmation::new(format!(
            "Transfer {amount} {unit} from {from_account} to {to_account}?"
        ))))
    }
}

impl Execute for Buy {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(
            &ctx.venues
                .futures()
                .trade()
                .order(self.order, OrderSide::Buy)
                .await?,
        )
    }
}

impl Execute for Sell {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(
            &ctx.venues
                .futures()
                .trade()
                .order(self.order, OrderSide::Sell)
                .await?,
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        commands::test_support::{offline_ctx, parse, venue_ctx},
        errors::ErrorCategory,
    };
    use serde_json::json;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

    /// The category a keyless command line reports.
    async fn keyless(argv: &[&str]) -> ErrorCategory {
        crate::commands::execute_command(&offline_ctx(None, None), parse(argv))
            .await
            .map(drop)
            .unwrap_err()
            .category()
    }

    #[tokio::test]
    async fn a_bad_order_argument_is_reported_before_a_missing_key() {
        let argv = [
            "futures",
            "order",
            "buy",
            "PF_XBTUSD",
            "1",
            "--type",
            "market",
            "--price",
            "100",
        ];
        assert_eq!(keyless(&argv).await, ErrorCategory::Validation);
    }

    #[tokio::test]
    async fn bad_batch_json_is_reported_before_a_missing_key() {
        let argv = ["futures", "batch-order", "not json"];
        assert_eq!(keyless(&argv).await, ErrorCategory::Validation);
    }

    /// Regression: the CLI exited 0 with `"result": "success"` after the
    /// exchange refused a post-only order that would have taken. Nothing
    /// executed, so no `verify_first`.
    #[tokio::test]
    async fn an_order_kraken_refuses_by_status_is_an_api_error() {
        let server = MockServer::start().await;
        Mock::given(path("/sendorder"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success", "serverTime": "2026-11-17T11:45:48.300Z",
                "sendStatus": {
                    "order_id": "a33f24c0-1a09-4f68-8b40-5ebcf33bc1a2",
                    "status": "postWouldExecute",
                    "receivedTime": "2026-11-17T11:45:48.299Z", "orderEvents": []
                }
            })))
            .mount(&server)
            .await;
        let argv = [
            "futures",
            "order",
            "buy",
            "PF_XBTUSD",
            "0.0001",
            "--type",
            "post",
            "--price",
            "64623",
        ];
        let err = crate::commands::execute_command(
            &venue_ctx(server.uri(), "test-api-key"),
            parse(&argv),
        )
        .await
        .map(drop)
        .unwrap_err();
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "api");
        assert_eq!(envelope["message"], "postWouldExecute");
        assert!(envelope.get("verify_first").is_none(), "{envelope}");
    }

    /// `futures edit-order` against `capture`, Kraken's reply to it.
    async fn edited(capture: &str) -> crate::errors::Result<crate::output::CommandOutput> {
        let body = std::fs::read(format!(
            "{}/../kraken-rest/fixtures/futures/{capture}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let server = MockServer::start().await;
        Mock::given(path("/editorder"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
            .mount(&server)
            .await;
        let argv = [
            "futures",
            "edit-order",
            "--order-id",
            "a33f52ec-b7ed-4579-be9f-0c220bebda7b",
            "--stop-price",
            "49000",
        ];
        crate::commands::execute_command(&venue_ctx(server.uri(), "test-api-key"), parse(&argv))
            .await
    }

    /// Regression: an edit of a stop, stop-limit or trailing stop applied at
    /// the venue but exited 1 with `verify_first`, its reply undecodable.
    #[tokio::test]
    async fn an_edited_trigger_answers_with_the_edited_order() {
        for (capture, quantity) in [
            ("trading.post_editorder.stop.json", 0.0001),
            ("trading.post_editorder.stop_limit.json", 0.0001),
            ("trading.post_editorder.stop_size.json", 0.0002),
            ("trading.post_editorder.trailing_stop.json", 0.0002),
        ] {
            let output = edited(capture)
                .await
                .unwrap_or_else(|e| panic!("{capture}: {e}"));
            let new = &output.data["editStatus"]["orderEvents"][0]["new"];
            assert_eq!(new["quantity"], json!(quantity), "{capture}");
            assert!(!output.rows.is_empty(), "{capture} has no table");
        }
    }

    #[tokio::test]
    async fn a_refused_trailing_stop_edit_is_an_api_error() {
        let err = edited("trading.post_editorder.trailing_stop_refused.json")
            .await
            .map(drop)
            .unwrap_err();
        let envelope = err.to_json_envelope();
        assert_eq!(envelope["error"], "api");
        assert_eq!(envelope["message"], "cannotEditTriggerPriceOfTrailingStop");
    }
}

delegate_execute!(FuturesOrderDirection { Buy, Sell });
delegate_execute!(FuturesCommand {
    Market,
    Trading,
    Ws,
    Paper
});
delegate_execute!(FuturesMarketCommand {
    Instruments,
    Tickers,
    Ticker,
    Orderbook,
    History,
    Feeschedules,
    InstrumentStatus,
    HistoricalFundingRates
});
delegate_execute!(FuturesTradingCommand {
    TradingInstruments,
    Accounts,
    OpenOrders,
    OrderStatus,
    Order,
    EditOrder,
    Cancel,
    CancelAll,
    CancelAfter,
    BatchOrder,
    Positions,
    Fills,
    Leverage,
    SetLeverage,
    PnlPreferences,
    SetPnlPreference,
    Notifications,
    HistoryExecutions,
    HistoryOrders,
    HistoryTriggers,
    HistoryAccountLogCsv,
    Transfers,
    Transfer,
    UnwindQueue,
    AssignmentPrograms,
    FeeScheduleVolumes,
    Subaccounts,
    SubaccountStatus,
    SetSubaccountStatus,
    WalletTransfer
});
