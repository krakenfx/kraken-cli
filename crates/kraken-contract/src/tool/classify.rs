//! A parsed command's own leaf, read off the value: what [`Classified`]
//! declares per type, reached from a whole [`Command`] without building the
//! surface.

use super::{Classified, CommandPath, Credentials, Effect, Service};
use crate::{
    account::AccountCommand,
    auth::AuthCommand,
    command::Command,
    earn::EarnCommand,
    explain::ExplainCommand,
    funding::{DepositCommand, WithdrawalCommand},
    futures::{FuturesCommand, FuturesMarketCommand, FuturesOrderDirection, FuturesTradingCommand},
    futures_paper::FuturesPaperCommand,
    futures_ws::FuturesWsCommand,
    lab::LabCommand,
    market::MarketCommand,
    order::OrderCommand,
    paper::{PaperCommand, PaperTradeCommand},
    plugin::PluginCommand,
    recipe::RecipeCommand,
    session::{SessionCommand, SessionRequestCommand, StateCommand},
    streamd::StreamdCommand,
    streaming::{StreamingCommand, Ws},
    subaccount::SubaccountCommand,
    tape::TapeCommand,
    workspace::WorkspaceCommand,
    ws::{ChannelCommand, MethodCommand, WsCommand},
};

/// What a command's leaf declares: where it sits, its service group, what it
/// does to the world and which key it signs with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Classification {
    pub path: CommandPath,
    pub service: Service,
    pub effect: Effect,
    pub credentials: Credentials,
}

impl Classification {
    /// Moves money or changes state on a real Kraken account, with no simulated
    /// equivalent.
    pub fn writes_the_real_account(&self) -> bool {
        self.effect == Effect::Dangerous && self.credentials.always_signs()
    }

    /// Changes the futures paper account, which is one account outside every
    /// workspace.
    pub fn writes_futures_paper(&self) -> bool {
        self.service == Service::FuturesPaper && self.effect != Effect::ReadOnly
    }
}

pub(crate) trait Classify {
    fn classification(&self) -> Classification;
}

impl Command {
    /// The leaf this command runs.
    pub fn classification(&self) -> Classification {
        Classify::classification(self)
    }
}

impl<T: Classified> Classify for T {
    fn classification(&self) -> Classification {
        Classification {
            path: T::PATH,
            service: T::SERVICE,
            effect: T::EFFECT,
            credentials: T::CREDENTIALS,
        }
    }
}

/// Each family answers with the variant it holds. A variant missing here fails
/// to compile as a non-exhaustive match, and a family missing fails where its
/// parent delegates to it.
macro_rules! delegate {
    ($($family:ty { $($variant:ident),+ $(,)? })+) => {
        $(
            impl Classify for $family {
                fn classification(&self) -> Classification {
                    match self {
                        $(Self::$variant(inner) => inner.classification(),)+
                    }
                }
            }
        )+
    };
}

delegate! {
    Command {
        Market, Account, Auth, Tape, Deposit, Earn, Explain, Feedback, Futures, Lab, Order, Paper,
        Plugin, Recipe, Subaccount, WalletTransfer, Withdraw, Withdrawal, Workspace, Streaming,
        Session, Playground, WhatsNew,
    }
    MarketCommand {
        Status, ServerTime, Assets, Pairs, Ticker, Ohlc, Orderbook, OrderbookGrouped, Trades,
        Spreads,
    }
    AccountCommand {
        Balance, ExtendedBalance, OrderbookL3, CreditLines, TradeBalance, OpenOrders, ClosedOrders,
        QueryOrders, TradesHistory, QueryTrades, Positions, Ledgers, QueryLedgers, Volume, Fees,
        ExportReport, ExportStatus, ExportRetrieve, ExportDelete,
    }
    AuthCommand { Login, Set, Show, Switch, Test, Reset }
    TapeCommand { List }
    DepositCommand { Methods, Addresses, Status }
    WithdrawalCommand { Methods, Addresses, Info, Status, Cancel }
    EarnCommand {
        Allocate, Deallocate, AllocateStatus, DeallocateStatus, Strategies, Allocations,
    }
    ExplainCommand { Pnl }
    FuturesCommand { Market, Trading, Ws, Paper }
    FuturesMarketCommand {
        Instruments, Tickers, Ticker, Orderbook, History, Feeschedules, InstrumentStatus,
        HistoricalFundingRates,
    }
    FuturesTradingCommand {
        TradingInstruments, Accounts, OpenOrders, OrderStatus, Order, EditOrder, Cancel, CancelAll,
        CancelAfter, BatchOrder, Positions, Fills, Leverage, SetLeverage, PnlPreferences,
        SetPnlPreference, Notifications, HistoryExecutions, HistoryOrders, HistoryTriggers,
        HistoryAccountLogCsv, Transfers, Transfer, UnwindQueue, AssignmentPrograms,
        FeeScheduleVolumes, Subaccounts, SubaccountStatus, SetSubaccountStatus, WalletTransfer,
    }
    FuturesOrderDirection { Buy, Sell }
    FuturesWsCommand {
        Ticker, Trades, Book, Fills, OpenOrders, OpenPositions, Balances, Notifications, AccountLog,
    }
    FuturesPaperCommand {
        Init, Reset, Balance, Status, Buy, Sell, Orders, OrderStatus, EditOrder, Cancel, CancelAll,
        BatchOrder, Positions, Fills, History, Leverage, SetLeverage,
    }
    LabCommand { Score, Curve, New, Show, Compare, Next }
    OrderCommand {
        Buy, Sell, Batch, Amend, Edit, Cancel, CancelBatch, CancelAll, CancelAfter,
    }
    PaperCommand { Init, Reset, Balance, Status, Trade }
    PaperTradeCommand { Buy, Sell, Orders, Cancel, CancelAll, History }
    PluginCommand { Init, List }
    RecipeCommand { Create, List, Show, Run }
    SubaccountCommand { Create, Transfer }
    WorkspaceCommand { Create, List, Show, Status, Balance, Reset, Promote, Report }
    StreamingCommand { Ws, Streamd, Record, Replay, Setup }
    WsCommand { Channel, Method }
    ChannelCommand { Ticker, Trades, Book, Level3, Ohlc, Instrument, Executions, Balances }
    MethodCommand {
        AddOrder, AmendOrder, CancelOrder, CancelAll, CancelAfter, BatchAdd, BatchCancel, Ping,
    }
    StreamdCommand { Start }
    SessionCommand { Start, Request }
    SessionRequestCommand { Stop, Show, List, Note, Decisions, State }
    StateCommand { Get, Set }
}

impl Classify for crate::account::FeeCommand {
    fn classification(&self) -> Classification {
        match &self.action {
            Some(crate::account::FeeAction::Paid(paid)) => paid.classification(),
            None => self.quote.classification(),
        }
    }
}

/// `ws` is a struct, not a family: its flags sit beside the subcommand.
impl Classify for Ws {
    fn classification(&self) -> Classification {
        self.cmd.classification()
    }
}
