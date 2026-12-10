//! The command tree's root: every family, as one enum.
//!
//! This is the type a proposal carries — the ground truth of what the CLI can
//! execute — so a policy engine matches on it directly instead of on JSON.

use crate::{
    account::AccountCommand,
    auth::AuthCommand,
    earn::EarnCommand,
    explain::ExplainCommand,
    feedback::Feedback,
    funding::{DepositCommand, WalletTransfer, Withdraw, WithdrawalCommand},
    futures::FuturesCommand,
    lab::LabCommand,
    market::MarketCommand,
    order::OrderCommand,
    paper::PaperCommand,
    playground::PlaygroundCommand,
    plugin::PluginCommand,
    recipe::RecipeCommand,
    session::SessionCommand,
    streaming::StreamingCommand,
    subaccount::SubaccountCommand,
    tape::TapeCommand,
    workspace::WorkspaceCommand,
};
use clap::Subcommand;

/// Every command this CLI can execute, as one enum.
/// Every variant is a newtype so the executing crate can delegate to one impl
/// per variant type.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Command {
    /// Public market data: ticker, orderbook, ohlc, trades, spreads, status.
    #[command(flatten)]
    Market(MarketCommand),
    /// Private account data: balances, orders, history, exports, L3 book.
    #[command(flatten)]
    Account(AccountCommand),
    /// Manage API credentials.
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Market memory: list every tape in the library.
    #[command(subcommand)]
    Tape(TapeCommand),
    /// Deposit methods and addresses.
    #[command(subcommand)]
    Deposit(DepositCommand),
    /// Earn/staking commands.
    #[command(subcommand)]
    Earn(EarnCommand),
    /// Explain a recorded session in plain terms.
    #[command(subcommand)]
    Explain(ExplainCommand),
    /// Submit product feedback (feature request, friction, or bug).
    #[command(long_about = crate::feedback::long_about())]
    #[schemars(description = crate::feedback::description())]
    Feedback(Feedback),
    /// Futures trading and market data.
    #[command(subcommand)]
    Futures(FuturesCommand),
    /// Autoresearch Lab: score recorded sessions against their own tape.
    #[command(subcommand)]
    Lab(LabCommand),
    /// Place and manage spot orders.
    #[command(subcommand)]
    Order(OrderCommand),
    /// Spot paper trading (simulated, no real money). For futures paper
    /// trading, use `kraken futures paper`.
    #[command(subcommand)]
    Paper(PaperCommand),
    /// Scaffold client extensions over the CLI's JSON contract.
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// Reusable recipes: package a finished session's setup for the next run.
    #[command(subcommand)]
    Recipe(RecipeCommand),
    /// Subaccount management.
    #[command(subcommand)]
    Subaccount(SubaccountCommand),
    /// Transfer between wallets.
    WalletTransfer(WalletTransfer),
    /// Make a withdrawal.
    Withdraw(Withdraw),
    /// Withdrawal methods.
    #[command(subcommand)]
    Withdrawal(WithdrawalCommand),
    /// Show the installed and latest CLI versions, the upgrade command, and
    /// notes and links for newer stable GitHub Releases. Includes commands,
    /// order types, markets and active fee promotions when the announcements
    /// explicitly list them. Read-only and keyless. If GitHub is unavailable,
    /// the latest version is unknown.
    WhatsNew(WhatsNew),
    /// Strategy workspaces: the account, created and funded once.
    #[command(subcommand)]
    Workspace(WorkspaceCommand),
    /// Interactive/streaming commands: ws, streamd, record, replay, setup.
    /// (`kraken-shell` and `kraken-mcp` are separate binaries, not verbs here.)
    #[command(flatten)]
    Streaming(StreamingCommand),
    /// Sessions: recorded windows over the account journal.
    #[command(subcommand)]
    Session(SessionCommand),
    /// Run a recorded session in the `playground` paper workspace. Create
    /// that workspace with explicit fees first.
    Playground(PlaygroundCommand),
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct WhatsNew {
    /// The active skill's `metadata.kraken_cli_version`. Checks whether that
    /// skill was shipped with an older CLI. With update checks disabled, the
    /// comparison runs locally and the latest release version stays unknown.
    #[arg(long, value_name = "VERSION")]
    pub skill_cli_version: Option<semver::Version>,
}

crate::tools! {
    /// The commands that sit at the root of the tree.
    fn root in [] of Command {
        Feedback          as "feedback"        => Feedback,  Local,     None, Tool
            where Given("input_string")
            example "kraken feedback bug --input-string \"order buy rejected with unclear error\" --llm-model claude-opus-4 -o json";
        WalletTransfer    as "wallet-transfer" => Funding,   Dangerous, Spot, Tool
            example "kraken wallet-transfer USD 1000 --from \"Spot Wallet\" --to \"Futures Wallet\"";
        Withdraw          as "withdraw"        => Funding,   Dangerous, Spot, Tool
            example "kraken withdraw BTC my-btc-wallet 0.1";
        WhatsNew          as "whats-new"       => Market,    ReadOnly,  None, Tool
            returns(kraken_release::WhatsNew)
            example "kraken whats-new -o json";
        PlaygroundCommand as "playground"      => Workspace, Local,     None, Stream
            example "kraken playground";
    }
}
