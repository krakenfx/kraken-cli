//! The signed-in Futures account: balances, orders, positions, preferences
//! and its event history.

mod tables;

use crate::{errors::Result, venue::Venue};
use kraken_contract::{futures as args, value_types::ContractType};
use kraken_rest::futures::{
    FuturesRest, Reply,
    account::{
        self as rest, Accounts, Acknowledged, AssignmentPrograms, FeeScheduleVolumes, Fills,
        LeveragePreferences, Notifications, OpenOrders, OpenPositions, PnlPreferences,
        TradingInstruments, UnwindQueue,
    },
    history::{self, ExecutionEvent, HistoryPage, OrderLifecycleEvent, TriggerLifecycleEvent},
    market::InstrumentType,
    trading::{OrdersStatus, OrdersStatusQuery},
};
use tables::AccountLog;

pub(crate) struct Account(pub(super) Venue<FuturesRest>);

impl Account {
    /// The contracts this key may trade.
    pub(crate) async fn trading_instruments(
        &self,
        args: args::TradingInstruments,
    ) -> Result<Reply<TradingInstruments>> {
        let query = rest::TradingInstrumentsQuery {
            contract_type: args.contract_type.map(instrument_type),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn accounts(&self) -> Result<Reply<Accounts>> {
        self.0.sign(&rest::AccountsQuery {}).await
    }

    pub(crate) async fn open_orders(&self) -> Result<Reply<OpenOrders>> {
        self.0.sign(&rest::OpenOrdersQuery {}).await
    }

    pub(crate) async fn order_status(
        &self,
        args: args::OrderStatus,
    ) -> Result<Reply<OrdersStatus>> {
        let query = OrdersStatusQuery {
            order_ids: args.order_ids,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn positions(&self) -> Result<Reply<OpenPositions>> {
        self.0.sign(&rest::OpenPositionsQuery {}).await
    }

    pub(crate) async fn fills(&self, args: args::Fills) -> Result<Reply<Fills>> {
        let query = rest::FillsQuery {
            last_fill_time: args.since,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn leverage(
        &self,
        args: args::Leverage,
    ) -> Result<Reply<LeveragePreferences>> {
        let query = rest::LeveragePreferencesQuery {
            symbol: args.symbol,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn set_leverage(
        &self,
        args: args::SetLeverage,
    ) -> Result<Reply<Acknowledged>> {
        let args::SetLeverage { symbol, leverage } = args;
        let request = rest::SetLeveragePreference {
            symbol,
            max_leverage: leverage.map(Into::into),
        };
        self.0.sign(&request).await
    }

    pub(crate) async fn pnl_preferences(&self) -> Result<Reply<PnlPreferences>> {
        self.0.sign(&rest::PnlPreferencesQuery {}).await
    }

    pub(crate) async fn set_pnl_preference(
        &self,
        args: args::SetPnlPreference,
    ) -> Result<Reply<Acknowledged>> {
        let args::SetPnlPreference { symbol, preference } = args;
        let request = rest::SetPnlPreference {
            symbol,
            pnl_preference: preference,
        };
        self.0.sign(&request).await
    }

    pub(crate) async fn notifications(&self) -> Result<Reply<Notifications>> {
        self.0.sign(&rest::NotificationsQuery {}).await
    }

    pub(crate) async fn unwind_queue(&self) -> Result<Reply<UnwindQueue>> {
        self.0.sign(&rest::UnwindQueueQuery {}).await
    }

    pub(crate) async fn assignment_programs(&self) -> Result<Reply<AssignmentPrograms>> {
        self.0.sign(&rest::AssignmentProgramsQuery {}).await
    }

    pub(crate) async fn fee_schedule_volumes(&self) -> Result<Reply<FeeScheduleVolumes>> {
        self.0.sign(&rest::FeeScheduleVolumesQuery {}).await
    }

    pub(crate) async fn executions(
        &self,
        args: args::HistoryExecutions,
    ) -> Result<HistoryPage<ExecutionEvent>> {
        let query = history::ExecutionsQuery {
            window: history_window(args.filter),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn order_events(
        &self,
        args: args::HistoryOrders,
    ) -> Result<HistoryPage<OrderLifecycleEvent>> {
        let query = history::OrderEventsQuery {
            window: history_window(args.filter),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn trigger_events(
        &self,
        args: args::HistoryTriggers,
    ) -> Result<HistoryPage<TriggerLifecycleEvent>> {
        let query = history::TriggerEventsQuery {
            window: history_window(args.filter),
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn account_log(&self, args: args::HistoryAccountLogCsv) -> Result<AccountLog> {
        let args::HistoryAccountLogCsv { since, before } = args;
        let request = history::AccountLogCsv {
            window: history::HistoryWindow {
                since,
                before,
                sort: None,
            },
        };
        let csv = self.0.download(&request).await?;
        Ok(AccountLog { csv })
    }
}

fn instrument_type(contract: ContractType) -> InstrumentType {
    match contract {
        ContractType::FuturesInverse => InstrumentType::FuturesInverse,
        ContractType::FuturesVanilla => InstrumentType::FuturesVanilla,
        ContractType::FlexibleFutures => InstrumentType::FlexibleFutures,
    }
}

fn history_window(window: args::HistoryWindow) -> history::HistoryWindow {
    let args::HistoryWindow {
        since,
        before,
        sort,
    } = window;
    history::HistoryWindow {
        since,
        before,
        sort,
    }
}
