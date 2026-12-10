//! Private account data commands.

mod paid;
use crate::value_types::{
    AssetClass, Closetime, L3Depth, LedgerTypeFilter, Pagination, RebaseOpts, ReportFormat,
    ReportType, TimeOptions, TradeType,
};
use clap::Subcommand;
use kraken_types::futures::futures_product;
pub(crate) use paid::fee_actions;
pub use paid::{FeeAction, FeeCommand, Paid, PaidSelection};
use std::path::PathBuf;

/// The `account` family: private reads of the configured Kraken account —
/// balances, orders, trade and ledger history, exports, and the L3 book.
#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AccountCommand {
    /// Get all cash balances.
    Balance(Balance),
    /// Get extended balances including credits and held amounts.
    ExtendedBalance(ExtendedBalance),
    /// Get the L3 order book. Each timestamp is Unix nanoseconds: a decimal
    /// string in MCP, an integer in CLI JSON.
    ///
    /// Authenticated market data: it needs credentials, so it lives with the
    /// account handlers rather than the unauthenticated `market` path.
    OrderbookL3(OrderbookL3),
    /// Get credit line details (VIP only).
    CreditLines(CreditLines),
    /// Get margin/equity trade balance summary.
    TradeBalance(TradeBalance),
    /// Get currently open orders.
    ///
    /// For a resting stop-loss or take-profit order, `descr.price` is the
    /// trigger and `descr.price2` is the limit for two-price orders.
    /// `stopprice` and `limitprice` can be zero before the trigger fires.
    /// A trailing stop reports signed offsets in `descr.price` and
    /// `descr.price2`; its current trigger and limit are in `stopprice` and
    /// `limitprice`.
    ///
    /// Kraken can report `descr.aclass: "forex"` for regular spot pairs.
    OpenOrders(OpenOrders),
    /// Get closed orders.
    ///
    /// For a resting stop-loss or take-profit order, `descr.price` is the
    /// trigger and `descr.price2` is the limit for two-price orders.
    /// `stopprice` and `limitprice` can be zero before the trigger fires.
    /// A trailing stop reports signed offsets in `descr.price` and
    /// `descr.price2`; its current trigger and limit are in `stopprice` and
    /// `limitprice`.
    ///
    /// Kraken can report `descr.aclass: "forex"` for regular spot pairs.
    ClosedOrders(ClosedOrders),
    /// Query specific orders by TXID.
    ///
    /// For a resting stop-loss or take-profit order, `descr.price` is the
    /// trigger and `descr.price2` is the limit for two-price orders.
    /// `stopprice` and `limitprice` can be zero before the trigger fires.
    /// A trailing stop reports signed offsets in `descr.price` and
    /// `descr.price2`; its current trigger and limit are in `stopprice` and
    /// `limitprice`.
    ///
    /// Kraken can report `descr.aclass: "forex"` for regular spot pairs.
    QueryOrders(QueryOrders),
    /// Get trade history.
    TradesHistory(TradesHistory),
    /// Query specific trades by TXID.
    QueryTrades(QueryTrades),
    /// Get open margin positions.
    Positions(Positions),
    /// Get ledger entries.
    Ledgers(Ledgers),
    /// Query specific ledger entries.
    QueryLedgers(QueryLedgers),
    /// Get 30-day trade volume and Kraken's raw fee-tier rows, keyed by
    /// Kraken's pair names. For the account's fee rates per pair, use `fees`.
    Volume(Volume),
    /// Get this account's fee rates: the maker and taker rate for each pair,
    /// and the next fee tier with how far each threshold is.
    ///
    /// Rates are percent strings: `"0.2000"` is 0.20%. A negative maker rate
    /// is a rebate. The fee is charged on top of an order's cost, and
    /// `--oflags fciq` or `--oflags fcib` on an order picks the fee currency.
    /// A rate holds until the account's fee tier or a fee promotion changes;
    /// promotions are not reported. Covers spot pairs, xStocks and Kraken
    /// Futures perpetual rates. Use a Futures symbol such as `PF_XBTUSD` for
    /// its derivatives fee schedule. Order estimates are for spot only.
    /// Read-only: places no order.
    /// Without a pair, returns only the 30-day volume and the tier inputs
    /// (spot volume, futures volume, assets on platform); any one threshold
    /// reaches a tier.
    ///
    /// With `--side` and `--volume` on one pair, also prices that order: a
    /// `cost` block with the fee and total as maker and as taker, the fee
    /// currency, and the likely role from the current book. Only a post-only
    /// order (`--oflags post`, limit orders only) is sure to pay the maker
    /// rate. The fee and total are what Kraken books for one fill, each in its
    /// currency's own decimals; an order filled in parts rounds each part.
    Fees(FeeCommand),
    /// Request an export report.
    ExportReport(ExportReport),
    /// Check export report status.
    ExportStatus(ExportStatus),
    /// Download an export report.
    ExportRetrieve(ExportRetrieve),
    /// Delete an export report.
    ExportDelete(ExportDelete),
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Balance {
    /// Omit assets whose balances are exactly zero.
    #[arg(long)]
    #[serde(default)]
    pub hide_zero: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExtendedBalance {}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct OrderbookL3 {
    /// Trading pair.
    pub pair: String,
    /// Number of price levels per side (0 for full book).
    #[arg(long, default_value = "100")]
    #[serde(default = "hundred_levels")]
    pub depth: L3Depth,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CreditLines {
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TradeBalance {
    /// Base asset for balance calculation (default: ZUSD).
    #[arg(long)]
    pub asset: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct OpenOrders {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Include trade details.
    #[arg(long)]
    #[serde(default)]
    pub trades: bool,
    /// Filter by user reference ID.
    #[arg(long, allow_negative_numbers = true)]
    pub userref: Option<i32>,
    /// Filter by client order ID.
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ClosedOrders {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Include trade details.
    #[arg(long)]
    #[serde(default)]
    pub trades: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub page: Pagination,
    /// User reference filter.
    #[arg(long, allow_negative_numbers = true)]
    pub userref: Option<i32>,
    /// Filter by client order ID.
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    /// Which time to use (open, close, both).
    #[arg(long)]
    pub closetime: Option<Closetime>,
    /// Consolidate trades by individual taker trades.
    #[arg(long)]
    #[serde(default)]
    pub consolidate_taker: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct QueryOrders {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Transaction IDs (comma-delimited, up to 50).
    #[arg(required = true, num_args = 1..)]
    #[serde(default)]
    pub txids: Vec<String>,
    /// Include trade details.
    #[arg(long)]
    #[serde(default)]
    pub trades: bool,
    /// User reference filter.
    #[arg(long, allow_negative_numbers = true)]
    pub userref: Option<i32>,
    /// Consolidate taker trades.
    #[arg(long)]
    #[serde(default)]
    pub consolidate_taker: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TradesHistory {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Trade type filter.
    #[arg(long = "type")]
    pub trade_type: Option<TradeType>,
    /// Include trades related to position in output.
    #[arg(long)]
    #[serde(default)]
    pub trades: bool,
    /// Consolidate trades by individual taker trades.
    #[arg(long)]
    #[serde(default)]
    pub consolidate_taker: bool,
    /// Include related ledger IDs for each trade (slower).
    #[arg(long)]
    #[serde(default)]
    pub ledgers: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub page: Pagination,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct QueryTrades {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Transaction IDs (comma-delimited, up to 20).
    #[arg(num_args = 1..)]
    #[serde(default)]
    pub txids: Vec<String>,
    /// Include trades related to position in output.
    #[arg(long)]
    #[serde(default)]
    pub trades: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Positions {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Filter by TXIDs.
    #[arg(long)]
    #[serde(default)]
    pub txid: Vec<String>,
    /// Include P&L calculations.
    #[arg(long)]
    #[serde(default)]
    pub show_pnl: bool,
    /// Consolidate positions by market/pair.
    #[arg(long)]
    pub consolidation: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Ledgers {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Filter by asset or comma-delimited list of assets.
    #[arg(long)]
    pub asset: Option<String>,
    /// Type of ledger to retrieve.
    #[arg(long = "type")]
    pub ledger_type: Option<LedgerTypeFilter>,
    /// Filter by asset class.
    #[arg(long, alias = "aclass")]
    pub asset_class: Option<AssetClass>,
    #[command(flatten)]
    #[serde(flatten)]
    pub page: Pagination,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct QueryLedgers {
    #[command(flatten)]
    #[serde(flatten)]
    pub timestamps: TimeOptions,
    /// Ledger IDs (comma-delimited, up to 20).
    #[arg(num_args = 1..)]
    #[serde(default)]
    pub ids: Vec<String>,
    /// Include trades related to position in output.
    #[arg(long)]
    #[serde(default)]
    pub trades: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Volume {
    /// Comma-delimited list of asset pairs for fee info.
    #[arg(long)]
    #[serde(default)]
    pub pair: Vec<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub rebase: RebaseOpts,
}

#[derive(
    Debug, Default, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct Fees {
    /// Spot pairs such as `BTC/USD`, `XBTUSD` or `AAPLx/USD`, and perpetual
    /// symbols such as `PF_XBTUSD`. The output names each pair as given.
    #[arg(num_args = 0..)]
    #[serde(default)]
    pub pairs: Vec<String>,
    /// Price an order on the one pair given: `buy` or `sell`. Adds a `cost`
    /// block with the fee and total as maker and as taker.
    #[arg(long, ignore_case = true)]
    pub side: Option<kraken_core::OrderSide>,
    /// The order's volume in the base asset, above zero.
    #[arg(long)]
    pub volume: Option<kraken_types::PositiveAmount>,
    /// Total quote-currency budget for a spot buy, including fees. Returns the
    /// base volume rounded down to a whole lot. Without --price, this quotes a
    /// market buy at the current ask, including market slippage in paper. A
    /// default paper limit buy uses the unadjusted ask. Give both commands the
    /// same --price to preview a limit buy. Market prices may move. The reserve
    /// for partial-fill rounding can leave funds unused. Outside a paper
    /// workspace this needs Query Funds.
    #[arg(long, conflicts_with = "volume")]
    pub spend: Option<kraken_types::PositiveAmount>,
    /// The order's limit price, above zero. Without it, a buy prices at the
    /// best ask and a sell at the best bid, as a market order fills.
    #[arg(long)]
    pub price: Option<kraken_types::PositiveAmount>,
    /// The currency the fee is charged in, as `--oflags fcib` (base) or
    /// `fciq` (quote) on the order. Default: quote, which Kraken charges on
    /// both sides when the order sets no flag.
    #[arg(long, ignore_case = true)]
    pub fee_currency: Option<kraken_core::FeePreference>,
}

/// A venue fee report or a spend quote sized from a paper workspace's rates.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum FeesOutput {
    Venue(kraken_fees::FeeReport),
    #[schemars(extend("additionalProperties" = false))]
    Paper {
        workspace: String,
        #[serde(flatten)]
        quote: kraken_fees::SpendQuote,
    },
}

/// What one `kraken fees` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeesRequest {
    Rates(Vec<String>),
    Spend {
        pair: String,
        budget: kraken_types::PositiveAmount,
        price: Option<kraken_types::PositiveAmount>,
    },
    /// `--side` prices an order on exactly one pair.
    Order {
        pair: String,
        side: kraken_core::OrderSide,
        volume: kraken_types::PositiveAmount,
        price: Option<kraken_types::PositiveAmount>,
        fee_currency: Option<kraken_core::FeePreference>,
    },
}

impl FeesRequest {
    /// Order costs and spend previews require a Spot pair in every workspace.
    pub fn require_spot_pair(pair: &str) -> Result<(), crate::error::InvalidRequest> {
        if futures_product(&pair.to_ascii_uppercase()).is_some() {
            return Err(crate::error::InvalidRequest::new(format!(
                "an order cost needs a spot pair such as BTC/USD, got {pair}"
            )));
        }
        Ok(())
    }
}

/// A tool call skips clap, so the flags' dependencies are checked here, for
/// both front-ends.
impl TryFrom<Fees> for FeesRequest {
    type Error = crate::error::InvalidRequest;

    fn try_from(fees: Fees) -> Result<Self, Self::Error> {
        let refuse = |why: &str| Err(crate::error::InvalidRequest::new(why));
        if let Some(budget) = fees.spend {
            if fees.volume.is_some()
                || fees.side == Some(kraken_core::OrderSide::Sell)
                || fees.fee_currency == Some(kraken_core::FeePreference::Base)
            {
                return refuse("spend sizes a buy in quote currency and excludes volume");
            }
            let Ok([pair]) = <[String; 1]>::try_from(fees.pairs) else {
                return refuse("spend prices one buy: name exactly one pair");
            };
            Self::require_spot_pair(&pair)?;
            return Ok(Self::Spend {
                pair,
                budget,
                price: fees.price,
            });
        }
        let (side, volume) = match (fees.side, fees.volume) {
            (Some(side), Some(volume)) => (side, volume),
            (None, None) if fees.price.is_none() && fees.fee_currency.is_none() => {
                return Ok(Self::Rates(fees.pairs));
            }
            (None, None) => {
                return refuse(
                    "a price or a fee currency prices an order: add the side and the volume",
                );
            }
            _ => return refuse("the side and the volume price an order together: give both"),
        };
        let Ok([pair]) = <[String; 1]>::try_from(fees.pairs) else {
            return refuse("the side prices an order on one pair: name exactly one pair");
        };
        Self::require_spot_pair(&pair)?;
        Ok(Self::Order {
            pair,
            side,
            volume,
            price: fees.price,
            fee_currency: fees.fee_currency,
        })
    }
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExportReport {
    /// Type of data to export (trades or ledgers).
    #[arg(long)]
    pub report: ReportType,
    /// Description for the export.
    #[arg(long)]
    pub description: String,
    /// File format.
    #[arg(long, default_value = "CSV")]
    #[serde(default = "csv_export")]
    pub format: ReportFormat,
    /// Comma-delimited list of fields to include (default: all).
    #[arg(long)]
    pub fields: Option<String>,
    /// UNIX timestamp for report start time (default: 1st of current month).
    #[arg(long)]
    pub starttm: Option<String>,
    /// UNIX timestamp for report end time (default: now).
    #[arg(long)]
    pub endtm: Option<String>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExportStatus {
    /// Report type (trades or ledgers).
    #[arg(long)]
    pub report: ReportType,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExportRetrieve {
    /// Report ID to retrieve.
    pub report_id: String,
    /// Output file path for the downloaded report.
    #[arg(long)]
    pub output_file: Option<PathBuf>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExportDelete {
    /// Report ID to delete.
    pub report_id: String,
}

/// Level-3 book depth when the caller names none.
fn hundred_levels() -> L3Depth {
    L3Depth::D100
}

/// The export format when the caller names none.
fn csv_export() -> ReportFormat {
    ReportFormat::Csv
}

crate::tools! {
    /// The `kraken account` commands.
    fn account in ["account"] of AccountCommand {
        Balance         as "balance"          => Account, ReadOnly,  Spot, Tool
            example "kraken balance -o json";
        ExtendedBalance as "extended-balance" => Account, ReadOnly,  Spot, Tool
            example "kraken extended-balance -o json";
        OrderbookL3     as "orderbook-l3"     => Account, ReadOnly,  Spot, Tool
            returns(kraken_types::level3::Book)
            example "kraken orderbook-l3 BTC/USD --depth 100";
        CreditLines     as "credit-lines"     => Account, ReadOnly,  Spot, Tool
            example "kraken credit-lines";
        TradeBalance    as "trade-balance"    => Account, ReadOnly,  Spot, Tool
            example "kraken trade-balance --asset ZUSD";
        OpenOrders      as "open-orders"      => Account, ReadOnly,  Spot, Tool
            returns(crate::order::output::OpenOrders)
            example "kraken open-orders -o json";
        ClosedOrders    as "closed-orders"    => Account, ReadOnly,  Spot, Tool
            returns(crate::order::output::ClosedOrders)
            example "kraken closed-orders --start 2025-01-01 -o json";
        QueryOrders     as "query-orders"     => Account, ReadOnly,  Spot, Tool
            where NonEmpty("txids")
            returns(crate::order::output::QueriedOrders)
            example "kraken query-orders OABC12-DEFG3-HIJKL4";
        TradesHistory   as "trades-history"   => Account, ReadOnly,  Spot, Tool
            example "kraken trades-history -o json";
        QueryTrades     as "query-trades"     => Account, ReadOnly,  Spot, Tool
            example "kraken query-trades TABC12-DEFG3-HIJKL4";
        Positions       as "positions"        => Account, ReadOnly,  Spot, Tool
            example "kraken positions --show-pnl -o json";
        Ledgers         as "ledgers"          => Account, ReadOnly,  Spot, Tool
            example "kraken ledgers --asset BTC --type trade -o json";
        QueryLedgers    as "query-ledgers"    => Account, ReadOnly,  Spot, Tool
            example "kraken query-ledgers LABC12-DEFG3-HIJKL4";
        Volume          as "volume"           => Account, ReadOnly,  Spot, Tool
            example "kraken volume --pair BTCUSD";
        Fees            as "fees"             => Account, ReadOnly,  Spot, Tool
            where Excludes("spend", &["volume"])
            returns(FeesOutput, structured_errors)
            example "kraken fees BTC/USD AAPLx/USD -o json";
        ExportReport    as "export-report"    => Account, Dangerous, Spot, Tool
            example "kraken export-report --report trades --description \"Q1 trades\"";
        ExportStatus    as "export-status"    => Account, ReadOnly,  Spot, Tool
            example "kraken export-status --report trades";
        ExportRetrieve  as "export-retrieve"  => Account, Dangerous, Spot, Tool
            example "kraken export-retrieve ABCD";
        ExportDelete    as "export-delete"    => Account, Dangerous, Spot, Tool
            example "kraken export-delete ABCD";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use serde_json::json;

    /// A root to parse against — the real one lives in the executing crate.
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: AccountCommand,
    }

    fn parse(args: &[&str]) -> AccountCommand {
        let argv = std::iter::once("kraken").chain(args.iter().copied());
        Cli::try_parse_from(argv).expect("fixture parses").command
    }

    /// Regression: `--userref -5` was read as an unknown flag.
    #[test]
    fn open_orders_reads_a_negative_userref_as_a_value() {
        let AccountCommand::OpenOrders(args) = parse(&["open-orders", "--userref", "-5"]) else {
            panic!("fixture is open-orders");
        };
        assert_eq!(args.userref, Some(-5));
    }

    #[test]
    fn closed_orders_reads_a_negative_userref_as_a_value() {
        let AccountCommand::ClosedOrders(args) = parse(&["closed-orders", "--userref", "-5"])
        else {
            panic!("fixture is closed-orders");
        };
        assert_eq!(args.userref, Some(-5));
    }

    #[test]
    fn query_orders_reads_a_negative_userref_as_a_value() {
        let AccountCommand::QueryOrders(args) =
            parse(&["query-orders", "OABC12-DEF34-GHI567", "--userref", "-5"])
        else {
            panic!("fixture is query-orders");
        };
        assert_eq!(args.userref, Some(-5));
    }

    fn fees(args: &[&str]) -> Result<FeesRequest, crate::error::InvalidRequest> {
        let AccountCommand::Fees(fees) = parse(&[&["fees"], args].concat()) else {
            panic!("fixture is fees");
        };
        FeesRequest::try_from(fees.quote)
    }

    #[test]
    fn a_half_described_order_is_refused() {
        for args in [
            &["BTC/USD", "--side", "buy"][..],
            &["BTC/USD", "--volume", "1"],
            &["BTC/USD", "--price", "60000"],
            &["BTC/USD", "--fee-currency", "base"],
            &["--side", "buy", "--volume", "1"],
            &["BTC/USD", "ETH/USD", "--side", "sell", "--volume", "1"],
        ] {
            let refusal = fees(args).expect_err("a half-described order is refused");
            // The message reads the same on the CLI and over MCP, which has no flags.
            assert!(!refusal.to_string().contains("--"), "{refusal}");
        }
    }

    #[test]
    fn pairs_alone_read_the_rates() {
        assert_eq!(
            fees(&["BTC/USD", "ETH/USD"]),
            Ok(FeesRequest::Rates(vec!["BTC/USD".into(), "ETH/USD".into()]))
        );
    }

    #[test]
    fn spend_prices_one_buy_in_quote_currency() {
        let request = |args| FeesRequest::try_from(serde_json::from_value::<Fees>(args).unwrap());
        for args in [
            json!({"pairs":["BTC/USD"], "spend":"50", "side":"sell"}),
            json!({"pairs":["BTC/USD"], "spend":"50", "fee_currency":"base"}),
            json!({"pairs":["BTC/USD"], "spend":"50", "volume":"1"}),
            json!({"pairs":[], "spend":"50"}),
            json!({"pairs":["BTC/USD","ETH/USD"], "spend":"50"}),
        ] {
            assert!(request(args.clone()).is_err(), "{args}");
        }
        for price in [None, Some("50000")] {
            let args = json!({"pairs":["BTC/USD"], "spend":"50", "price":price});
            assert_eq!(
                request(args),
                Ok(FeesRequest::Spend {
                    pair: "BTC/USD".into(),
                    budget: "50".parse().unwrap(),
                    price: price.map(|p| p.parse().unwrap()),
                })
            );
        }
    }

    /// Regression: `--volume 0` priced an order at a zero fee.
    #[test]
    fn the_flags_refuse_a_zero_volume_or_price() {
        for args in [
            &["fees", "BTC/USD", "--side", "buy", "--volume", "0"][..],
            &[
                "fees", "BTC/USD", "--side", "buy", "--volume", "1", "--price", "0.0",
            ],
        ] {
            let argv = std::iter::once("kraken").chain(args.iter().copied());
            let Err(refusal) = Cli::try_parse_from(argv) else {
                panic!("{args:?} must be refused");
            };
            assert!(refusal.to_string().contains("is zero"), "{refusal}");
        }
    }

    #[test]
    fn the_mcp_arguments_refuse_a_zero_volume_or_price() {
        for arguments in [
            json!({ "pairs": ["BTC/USD"], "side": "buy", "volume": "0" }),
            json!({ "pairs": ["BTC/USD"], "side": "buy", "volume": "1", "price": "0.0" }),
        ] {
            let refusal = serde_json::from_value::<Fees>(arguments.clone())
                .expect_err("a zero amount is refused");
            assert!(
                refusal.to_string().contains("is zero"),
                "{arguments}: {refusal}"
            );
        }
    }
}
