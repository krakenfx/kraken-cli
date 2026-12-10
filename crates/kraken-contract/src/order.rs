//! Spot trading: the `order` command family.

pub mod output;

use crate::{error::InvalidRequest, value_types::AssetClass};
use clap::Subcommand;
use kraken_types::{
    Amount, ClOrdId, TxId,
    trade::{
        CancelOrderBatchRequest, CloseOrderType, ConditionalClose, OFlag, OrderType, Price, Side,
        StpType, TimeInForce, TradeError, TriggerKind, TxIds,
    },
};
use serde::de::{DeserializeOwned, IntoDeserializer as _};
use std::path::PathBuf;

/// The `order` family: placing and managing spot orders. Mode-routed — the
/// same verbs reach the simulator, a live workspace's ledger, or the venue.
#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum OrderCommand {
    /// Place a buy order.
    ///
    /// Routed by workspace mode: fills on the paper journal inside a paper
    /// workspace, trades the real account otherwise. Inside a live
    /// workspace, an order spending beyond what the allocation ledger holds
    /// free of resting orders is refused before the venue (a validation
    /// envelope), the order that pays the allocated asset back in included;
    /// an over-allocated or unverified allocation never refuses that one.
    Buy(Buy),
    /// Place a sell order.
    ///
    /// Routed by workspace mode: fills on the paper journal inside a paper
    /// workspace, trades the real account otherwise. Inside a live
    /// workspace, an order spending beyond what the allocation ledger holds
    /// free of resting orders is refused before the venue (a validation
    /// envelope), the order that pays the allocated asset back in included;
    /// an over-allocated or unverified allocation never refuses that one.
    Sell(Sell),
    /// Submit batch orders from a JSON file (2-15 orders). It has no inline
    /// form, so kraken-mcp can run it only when started with
    /// `--allow-local-files`.
    Batch(Batch),
    /// Amend a live order in-place (preserves queue priority and identifiers).
    Amend(Amend),
    /// Edit (cancel+replace) an order.
    Edit(Edit),
    /// Cancel an open order by txid, userref, or client order ID.
    ///
    /// Routed by workspace mode: inside a paper workspace it cancels on the
    /// workspace journal (a single txid only). Against the real account it
    /// sends one CancelOrder per transaction ID so each order's outcome is
    /// known — a sweep that only partly succeeds exits 1 with an `api`
    /// envelope carrying `cancelled` and `failed` lists,
    /// and only venue-confirmed cancels are recorded locally. Inside a live
    /// workspace it reconciles first and cancels only the order IDs that
    /// workspace recorded, never the account-wide CancelAll.
    Cancel(Cancel),
    /// Cancel orders in one request: 2 to 50 distinct txids, userrefs and
    /// client order IDs. For one order, use `order cancel`.
    CancelBatch(CancelBatch),
    /// Cancel all open orders.
    ///
    /// Routed by workspace mode: inside a paper workspace it cancels on the
    /// workspace journal. Against the real account it sends Kraken's
    /// account-wide CancelAll and returns the `count` Kraken reports. A
    /// pending reply leaves locally open orders and their reservations in
    /// place. Otherwise it checks those orders with Kraken even when
    /// `count` is zero. The journal records confirmed zero-fill
    /// cancellations and releases reservations for terminal orders with
    /// fills. Other orders stay open with their reservations. Inside
    /// a live workspace it reconciles first and cancels only the order IDs
    /// that workspace recorded, one CancelOrder each, never the account-wide
    /// CancelAll; a sweep that only partly succeeds exits 1 with an `api`
    /// envelope carrying `cancelled` and `failed` lists.
    CancelAll(CancelAll),
    /// Dead man's switch — cancel all orders after timeout.
    CancelAfter(CancelAfter),
}

// Buy and sell take the same arguments; only the order side differs. The
// executing crate implements its work trait per variant type, so each side is a
// distinct thin wrapper flattening the shared set rather than a field on one.
#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Buy {
    #[command(flatten)]
    #[serde(flatten)]
    pub order: OrderRequest,
    /// Order volume in the base asset.
    #[arg(required_unless_present = "spend", conflicts_with = "spend")]
    pub volume: Option<Amount>,
    /// Total quote-currency budget including the fee. Live sizing requires
    /// Query Funds, including for validation. A limit buy defaults to the ask
    /// unless post-only, which requires a price. The limit budget covers
    /// rounding on each fill and can leave funds unused. A market price can
    /// move.
    #[arg(long)]
    pub spend: Option<kraken_types::PositiveAmount>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Sell {
    #[command(flatten)]
    #[serde(flatten)]
    pub order: OrderRequest,
    /// Order volume.
    pub volume: Amount,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct OrderRequest {
    /// Trading pair (e.g. XBTUSD).
    pub pair: String,
    /// Order type (market, limit, iceberg, stop-loss, take-profit,
    /// stop-loss-limit, take-profit-limit, trailing-stop,
    /// trailing-stop-limit, settle-position).
    #[arg(long, default_value = "limit")]
    #[serde(default = "limit_order")]
    pub r#type: String,
    /// Price (required for non-market orders): absolute (50000), or relative
    /// to the last trade as +10/-10 or +1.5%/-2%. A trailing stop takes only
    /// an offset written with +: its distance from the market price.
    #[arg(long, allow_hyphen_values = true)]
    pub price: Option<Price>,
    /// Limit price for stop-loss-limit, take-profit-limit, and
    /// trailing-stop-limit orders, in --price's forms.
    #[arg(long, allow_hyphen_values = true)]
    pub price2: Option<Price>,
    /// Display volume for iceberg orders (visible portion in the order book).
    #[arg(long)]
    pub displayvol: Option<Amount>,
    /// Price signal for triggered orders (last or index). Applies to stop-loss,
    /// stop-loss-limit, take-profit, take-profit-limit, trailing-stop,
    /// trailing-stop-limit.
    #[arg(long)]
    pub trigger: Option<String>,
    /// Leverage.
    #[arg(long)]
    pub leverage: Option<u8>,
    /// Reduce-only flag.
    #[arg(long)]
    #[serde(default)]
    pub reduce_only: bool,
    /// Time-in-force (GTC, IOC, GTD).
    #[arg(long)]
    pub timeinforce: Option<String>,
    /// Start time.
    #[arg(long)]
    pub start_time: Option<String>,
    /// Expire time.
    #[arg(long)]
    pub expire_time: Option<String>,
    /// User reference ID (signed 32-bit, for tagging groups of orders).
    #[arg(long, allow_negative_numbers = true)]
    pub userref: Option<i32>,
    /// Client order ID (mutually exclusive with userref).
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    /// Order flags (comma-delimited: post, fcib, fciq, nompp, viqc).
    #[arg(long)]
    pub oflags: Option<String>,
    /// Self-trade prevention type (cancel-newest, cancel-oldest, cancel-both).
    #[arg(long)]
    pub stptype: Option<String>,
    /// Conditional close order type (limit, stop-loss, take-profit,
    /// stop-loss-limit, take-profit-limit, trailing-stop,
    /// trailing-stop-limit).
    #[arg(long)]
    pub close_ordertype: Option<String>,
    /// Conditional close order price, in --price's forms.
    #[arg(long, allow_hyphen_values = true)]
    pub close_price: Option<Price>,
    /// Conditional close order secondary price, in --price's forms.
    #[arg(long, allow_hyphen_values = true)]
    pub close_price2: Option<Price>,
    /// RFC3339 deadline for the order to reach the matching engine.
    #[arg(long)]
    pub deadline: Option<String>,
    /// Validate only (do not submit).
    #[arg(long)]
    #[serde(default)]
    pub validate: bool,
    /// Asset class (required for non-crypto pairs, e.g. tokenized_asset for
    /// xstocks).
    #[arg(long)]
    pub asset_class: Option<AssetClass>,
    /// Rationale to record in the decision log: the active session's when one
    /// is recording, else the workspace's, or the real account's outside one.
    #[arg(long)]
    pub reason: Option<String>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Batch {
    /// Path to JSON file containing order array, in Kraken's AddOrderBatch
    /// field names without `pair`. kraken-mcp reads it only when started with
    /// `--allow-local-files`.
    pub json_file: PathBuf,
    /// Asset pair every order in the batch is placed on.
    #[arg(long)]
    pub pair: String,
    /// Asset class (required for non-crypto pairs, e.g. tokenized_asset for
    /// xstocks).
    #[arg(long)]
    pub asset_class: Option<AssetClass>,
    /// RFC3339 deadline for the batch to reach the matching engine.
    #[arg(long)]
    pub deadline: Option<String>,
    /// Validate only (do not submit).
    #[arg(long)]
    #[serde(default)]
    pub validate: bool,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Amend {
    /// Kraken transaction ID of the order to amend (either txid or --cl-ord-id
    /// required).
    #[arg(long)]
    pub txid: Option<String>,
    /// Client order ID of the order to amend (either --txid or --cl-ord-id
    /// required).
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    /// New order quantity in base asset.
    #[arg(long)]
    pub order_qty: Option<Amount>,
    /// New display quantity for iceberg orders (min 1/15 of remaining
    /// quantity).
    #[arg(long)]
    pub display_qty: Option<Amount>,
    /// New limit price: absolute, or relative as +10/-10 or +1.5%/-2%.
    #[arg(long, allow_hyphen_values = true)]
    pub limit_price: Option<Price>,
    /// New trigger price for triggered order types, in --limit-price's forms.
    #[arg(long, allow_hyphen_values = true)]
    pub trigger_price: Option<Price>,
    /// Trading pair (required for non-crypto pairs, e.g. xstocks).
    #[arg(long)]
    pub pair: Option<String>,
    /// Reject amend if limit price change would cause immediate match.
    #[arg(long)]
    #[serde(default)]
    pub post_only: bool,
    /// RFC3339 deadline (min now()+2s, max now()+60s).
    #[arg(long)]
    pub deadline: Option<String>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Edit {
    /// Transaction ID of the order to edit.
    pub txid: String,
    /// New volume.
    #[arg(long)]
    pub volume: Option<Amount>,
    /// New price: absolute, or relative as +10/-10 or +1.5%/-2%.
    #[arg(long, allow_hyphen_values = true)]
    pub price: Option<Price>,
    /// Trading pair.
    #[arg(long)]
    pub pair: Option<String>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Cancel {
    /// Transaction ID(s) or userref (comma-separated for multiple). Kraken
    /// matches only a positive userref here; cancel orders with a negative
    /// userref with `order cancel-batch`.
    #[arg(num_args = 1.., allow_negative_numbers = true)]
    #[serde(default)]
    pub txids: Vec<String>,
    /// Cancel by client order ID instead of txid.
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    /// Rationale to record in the decision log: the active session's when one
    /// is recording, else the workspace's, or the real account's outside one.
    #[arg(long)]
    pub reason: Option<String>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CancelBatch {
    /// Transaction IDs or user references; a comma list counts as several.
    /// Counted with the client order IDs: 2 to 50 distinct ids per batch. On
    /// the command line, give a negative userref its own argument (`-7 -42`).
    #[arg(num_args = 1.., allow_negative_numbers = true)]
    #[serde(default)]
    pub txids: Vec<String>,
    /// Client order IDs to cancel, counted with the txids.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub cl_ord_ids: Vec<String>,
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CancelAll {}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CancelAfter {
    /// Timeout in seconds (0 to disable).
    pub timeout: u64,
}

/// The order type Kraken assumes when the caller names none.
fn limit_order() -> String {
    "limit".to_owned()
}

impl TryFrom<&Buy> for kraken_types::trade::OrderRequest {
    type Error = TradeError;

    fn try_from(buy: &Buy) -> Result<Self, Self::Error> {
        let volume =
            buy.volume
                .filter(|_| buy.spend.is_none())
                .ok_or_else(|| TradeError::InvalidOrder {
                    detail: "give a volume or resolve the spend budget first".into(),
                })?;
        buy.order.sized(Side::Buy, volume.into())
    }
}

impl TryFrom<&Sell> for kraken_types::trade::OrderRequest {
    type Error = TradeError;

    fn try_from(sell: &Sell) -> Result<Self, Self::Error> {
        sell.order.sized(Side::Sell, sell.volume.into())
    }
}

impl TryFrom<CancelBatch> for CancelOrderBatchRequest {
    type Error = TradeError;

    fn try_from(args: CancelBatch) -> Result<Self, Self::Error> {
        let targets = kraken_types::trade::CancelTarget::listed(&args.txids)
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(targets, args.cl_ord_ids)
    }
}

/// The one order an amend, or a cancel by client order id, names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderRef {
    Txid(TxId),
    ClientOrderId(String),
}

impl TryFrom<&Amend> for OrderRef {
    type Error = InvalidRequest;

    fn try_from(amend: &Amend) -> Result<Self, Self::Error> {
        match (&amend.txid, &amend.cl_ord_id) {
            (Some(txid), None) => Ok(Self::Txid(TxId::new(txid.as_str()))),
            (None, Some(id)) => Ok(Self::ClientOrderId(id.clone())),
            (None, None) => Err(InvalidRequest::new(
                "Either --txid or --cl-ord-id is required for amend",
            )),
            (Some(_), Some(_)) => Err(InvalidRequest::new(
                "Only one of --txid or --cl-ord-id should be provided",
            )),
        }
    }
}

/// The orders one `order cancel` names: txids, or a single client order id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelTarget {
    Txids(TxIds),
    ClientOrderId(String),
}

impl TryFrom<&Cancel> for CancelTarget {
    type Error = InvalidRequest;

    fn try_from(cancel: &Cancel) -> Result<Self, Self::Error> {
        match (cancel.txids.is_empty(), &cancel.cl_ord_id) {
            (true, None) => Err(InvalidRequest::new(
                "Provide txid(s) or --cl-ord-id to cancel",
            )),
            (false, Some(_)) => Err(InvalidRequest::new(
                "Provide either txid(s) or --cl-ord-id, not both",
            )),
            (true, Some(id)) => Ok(Self::ClientOrderId(id.clone())),
            (false, None) => Ok(Self::Txids(TxIds::try_from(cancel.txids.clone())?)),
        }
    }
}

impl OrderRequest {
    /// The venue flags shared by sizing and order placement.
    pub fn flags(&self) -> Result<Vec<OFlag>, TradeError> {
        self.oflags
            .as_deref()
            .map_or_else(|| Ok(Vec::new()), order_flags)
    }

    /// Build the venue request with the supplied or fee-budgeted base quantity.
    pub fn sized(
        &self,
        side: Side,
        volume: rust_decimal::Decimal,
    ) -> Result<kraken_types::trade::OrderRequest, TradeError> {
        trade_request(self, side, volume)
    }
}

/// The typed request these arguments name, before its rules are checked:
/// [`kraken_types::trade::OrderRequest::validate`] is the caller's next step.
fn trade_request(
    args: &OrderRequest,
    side: Side,
    volume: rust_decimal::Decimal,
) -> Result<kraken_types::trade::OrderRequest, TradeError> {
    // Exhaustive: an argument added here must reach the request or be named
    // as the CLI's own.
    let OrderRequest {
        pair,
        r#type,
        price,
        price2,
        displayvol,
        trigger,
        leverage,
        reduce_only,
        timeinforce,
        start_time,
        expire_time,
        userref,
        cl_ord_id,
        oflags: _,
        stptype,
        close_ordertype,
        close_price,
        close_price2,
        deadline,
        validate,
        // Not order parameters: Kraken's asset class and the decision log.
        asset_class: _,
        reason: _,
    } = args;
    let mut request = kraken_types::trade::OrderRequest::new(pair, volume, side)
        .order_type(wire_token::<OrderType>("--type", r#type, ORDER_TYPES)?)
        .validate_only(*validate);
    request.price = *price;
    request.price2 = *price2;
    request.display_vol = displayvol.map(Into::into);
    request.trigger = trigger
        .as_deref()
        .map(|raw| wire_token::<TriggerKind>("--trigger", raw, "last, index"))
        .transpose()?;
    request.leverage = *leverage;
    request.reduce_only = reduce_only.then_some(true);
    request.time_in_force = timeinforce
        .as_deref()
        .map(|raw| {
            wire_token::<TimeInForce>(
                "--timeinforce",
                &raw.to_ascii_lowercase(),
                "GTC, IOC, GTD, FOK",
            )
        })
        .transpose()?;
    request.start_time.clone_from(start_time);
    request.expire_time.clone_from(expire_time);
    request.deadline.clone_from(deadline);
    request.userref = *userref;
    request.cl_ord_id = cl_ord_id.as_deref().map(client_order_id).transpose()?;
    request.oflags = args.flags()?;
    request.stp_type = stptype
        .as_deref()
        .map(|raw| {
            raw.parse::<StpType>().map_err(|_| {
                unknown(
                    "--stptype",
                    raw,
                    "cancel-newest, cancel-oldest, cancel-both",
                )
            })
        })
        .transpose()?;
    request.conditional_close =
        conditional_close(close_ordertype.as_deref(), *close_price, *close_price2)?;
    Ok(request)
}

const ORDER_TYPES: &str = "market, limit, iceberg, stop-loss, take-profit, stop-loss-limit, \
                           take-profit-limit, trailing-stop, trailing-stop-limit, settle-position";

/// A flag's value in its exact wire spelling.
fn wire_token<T: DeserializeOwned>(flag: &str, raw: &str, valid: &str) -> Result<T, TradeError> {
    T::deserialize(raw.into_deserializer())
        .map_err(|_: serde::de::value::Error| unknown(flag, raw, valid))
}

fn unknown(flag: &str, raw: &str, valid: &str) -> TradeError {
    TradeError::InvalidOrder {
        detail: format!("{flag} {raw:?} is not one of {valid}"),
    }
}

fn client_order_id(raw: &str) -> Result<ClOrdId, TradeError> {
    ClOrdId::new(raw).map_err(|err| TradeError::InvalidOrder {
        detail: format!(
            "--cl-ord-id {raw:?}: {}",
            err.to_string().trim_end_matches('.')
        ),
    })
}

fn order_flags(csv: &str) -> Result<Vec<OFlag>, TradeError> {
    csv.split(',')
        .map(|flag| {
            flag.parse()
                .map_err(|_| unknown("--oflags", flag, "post, fcib, fciq, nompp, viqc"))
        })
        .collect()
}

/// The close leg the three `--close-*` flags name; the SDK's leg always has
/// its price.
fn conditional_close(
    ordertype: Option<&str>,
    price: Option<Price>,
    price2: Option<Price>,
) -> Result<Option<ConditionalClose>, TradeError> {
    let Some(raw) = ordertype else {
        return if price.is_some() || price2.is_some() {
            Err(TradeError::InvalidOrder {
                detail: "close_ordertype is required when close_price or close_price2 is set"
                    .into(),
            })
        } else {
            Ok(None)
        };
    };
    let ordertype: CloseOrderType = raw.parse().map_err(|_| {
        unknown(
            "--close-ordertype",
            raw,
            "limit, stop-loss, take-profit, stop-loss-limit, take-profit-limit, trailing-stop, \
             trailing-stop-limit",
        )
    })?;
    let price = price.ok_or_else(|| TradeError::InvalidOrder {
        detail: "--close-price is required with --close-ordertype".into(),
    })?;
    let close = ConditionalClose::new(ordertype, price);
    Ok(Some(match price2 {
        Some(price2) => close.price2(price2),
        None => close,
    }))
}

crate::tools! {
    /// The `kraken order` commands.
    fn order in ["order"] of OrderCommand {
        Buy         as "buy"          => Trade, PaperSafe, Spot, Tool
            where ExactlyOne(&["volume", "spend"])
            returns(crate::order::output::SpotPlacement)
            example "kraken order buy BTC/USD 0.001 --type limit --price 50000 --validate";
        Sell        as "sell"         => Trade, PaperSafe, Spot, Tool
            returns(crate::order::output::SpotPlacement)
            example "kraken order sell BTC/USD 0.001 --type limit --price 100000 --validate";
        Batch       as "batch"        => Trade, Dangerous, Spot, Tool
            returns(crate::order::output::SpotBatch)
            example "kraken order batch orders.json --pair BTC/USD --validate";
        Amend       as "amend"        => Trade, Dangerous, Spot, Tool
            returns(crate::order::output::SpotAmend)
            example "kraken order amend --txid OABC12-DEFG3-HIJKL4 --limit-price 51000";
        Edit        as "edit"         => Trade, Dangerous, Spot, Tool
            returns(crate::order::output::SpotEdit)
            example "kraken order edit OABC12-DEFG3-HIJKL4 --price 52000";
        Cancel      as "cancel"       => Trade, PaperSafe, Spot, Tool
            returns(crate::order::output::SpotCancel)
            example "kraken order cancel OABC12-DEFG3-HIJKL4";
        CancelBatch as "cancel-batch" => Trade, Dangerous, Spot, Tool
            example "kraken order cancel-batch OABC12-DEFG3-HIJKL4 OEFGH56-IJKL7-MNOP8";
        CancelAll   as "cancel-all"   => Trade, PaperSafe, Spot, Tool
            example "kraken order cancel-all --yes";
        CancelAfter as "cancel-after" => Trade, Dangerous, Spot, Tool
            example "kraken order cancel-after 60";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// A root to parse against — the real one lives in the executing crate.
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: OrderCommand,
    }

    fn parse(args: &[&str]) -> OrderCommand {
        let argv = std::iter::once("kraken").chain(args.iter().copied());
        Cli::try_parse_from(argv).expect("fixture parses").command
    }

    #[test]
    fn a_parsed_order_survives_the_round_trip() {
        let wire = serde_json::to_string(&parse(&[
            "buy",
            "BTCUSD",
            "0.5",
            "--type",
            "limit",
            "--price",
            "50000",
            "--userref",
            "42",
        ]))
        .expect("serialize");

        let decoded: OrderCommand = serde_json::from_str(&wire).expect("a proposal must decode");
        assert_eq!(
            serde_json::to_string(&decoded).expect("re-serialize"),
            wire,
            "the value decoded must be the value the CLI proposed"
        );
    }

    /// A shared arg group is flattened on both layers, so one declaration is
    /// one shape: the JSON keys are the CLI flags. Pinned because the tool
    /// surface derives its schema from this shape — re-nesting
    /// `OrderRequest` under an `order` key would move every order field one
    /// level down for every client.
    #[test]
    fn a_flattened_arg_group_is_flat_on_the_wire() {
        let wire = serde_json::to_value(parse(&["buy", "BTCUSD", "0.5"])).expect("serialize");
        assert_eq!(wire["buy"]["pair"], "BTCUSD");
        assert_eq!(wire["buy"]["volume"], "0.5");
        assert!(
            wire["buy"]["order"].is_null(),
            "the group name must not survive as a key: {wire}"
        );
    }

    fn trade(args: &[&str]) -> Result<kraken_types::trade::OrderRequest, TradeError> {
        match parse(args) {
            OrderCommand::Buy(buy) => kraken_types::trade::OrderRequest::try_from(&buy),
            OrderCommand::Sell(sell) => kraken_types::trade::OrderRequest::try_from(&sell),
            _ => panic!("fixture is a buy or a sell"),
        }
    }

    fn refusal(args: &[&str]) -> String {
        trade(args).expect_err("fixture is refused").to_string()
    }

    fn cancel_batch(args: &[&str]) -> Result<CancelOrderBatchRequest, TradeError> {
        let OrderCommand::CancelBatch(batch) = parse(args) else {
            panic!("fixture is a cancel-batch");
        };
        batch.try_into()
    }

    /// clap reads a hyphen token as a flag unless all of it is a number.
    #[test]
    fn a_negative_userref_needs_its_own_argument() {
        assert!(Cli::try_parse_from(["kraken", "cancel-batch", "-7,-42"]).is_err());
        let (targets, cl_ord_ids) =
            cancel_batch(&["cancel-batch", "-7", "-42", "OA", "--cl-ord-ids", "c1"])
                .unwrap()
                .into_parts();
        assert_eq!(
            targets,
            [
                kraken_types::trade::CancelTarget::UserRef(-7),
                kraken_types::trade::CancelTarget::UserRef(-42),
                kraken_types::trade::CancelTarget::TxId(TxId::new("OA")),
            ]
        );
        assert_eq!(cl_ord_ids, ["c1"]);
    }

    /// Regression: after `--`, clap took `--cl-ord-ids 123` as two ids, and
    /// `123` cancelled every order with that userref.
    #[test]
    fn a_flag_read_as_an_id_is_refused_before_signing() {
        let err = cancel_batch(&["cancel-batch", "--", "-7,-42", "--cl-ord-ids", "123"])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(r#""--cl-ord-ids" is neither a txid nor a userref"#),
            "{err}"
        );
    }

    /// Regression: `--price -5%` was read as an unknown flag; only
    /// `--price=-5%` parsed.
    #[test]
    fn a_negative_relative_price_is_a_value_not_a_flag() {
        let request = trade(&[
            "sell",
            "XBTUSD",
            "1",
            "--type",
            "stop-loss-limit",
            "--price",
            "-5%",
            "--price2",
            "-10",
        ])
        .unwrap();
        assert_eq!(
            request.price.map(Price::to_rest_form).as_deref(),
            Some("-5%")
        );
        assert_eq!(
            request.price2.map(Price::to_rest_form).as_deref(),
            Some("-10")
        );
    }

    #[test]
    fn a_negative_relative_amend_price_is_a_value_not_a_flag() {
        let OrderCommand::Amend(amend) = parse(&[
            "amend",
            "--txid",
            "O1",
            "--limit-price",
            "-2%",
            "--trigger-price",
            "-10",
        ]) else {
            panic!("fixture is an amend");
        };
        assert_eq!(amend.limit_price, Some("-2%".parse().unwrap()));
        assert_eq!(amend.trigger_price, Some("-10".parse().unwrap()));
    }

    /// Regression: `--userref -42` was read as an unknown flag.
    #[test]
    fn a_negative_userref_is_a_value_not_a_flag() {
        let request = trade(&["buy", "XBTUSD", "1", "--userref", "-42"]).unwrap();
        assert_eq!(request.userref, Some(-42));
    }

    /// Regression: `0_01` reached Kraken as volume 1.
    #[test]
    fn an_amount_outside_the_grammar_is_refused_at_the_parse() {
        for args in [
            &["buy", "XBTUSD", "0_01"][..],
            &["buy", "XBTUSD", "1", "--price", "5_0000"],
            &[
                "buy",
                "XBTUSD",
                "1",
                "--type",
                "iceberg",
                "--displayvol",
                "1e-3",
            ],
            &["amend", "--txid", "O1", "--order-qty", "0_01"],
            &["edit", "O1", "--price", "#5"],
        ] {
            let argv = std::iter::once("kraken").chain(args.iter().copied());
            assert!(Cli::try_parse_from(argv).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_arguments_become_the_typed_request() {
        let request = trade(&[
            "sell",
            "XBTUSD",
            "0.5",
            "--type",
            "stop-loss-limit",
            "--price",
            "48000",
            "--price2=-100",
            "--trigger",
            "index",
            "--timeinforce",
            "gtc",
            "--oflags",
            "post,viqc",
            "--stptype",
            "cancel-both",
            "--userref",
            "7",
            "--validate",
        ])
        .unwrap();
        assert_eq!(request.side, Side::Sell);
        assert_eq!(request.order_type, OrderType::StopLossLimit);
        assert_eq!(
            request.price2.map(Price::to_rest_form).as_deref(),
            Some("-100")
        );
        assert_eq!(request.trigger, Some(TriggerKind::Index));
        assert_eq!(request.time_in_force, Some(TimeInForce::Gtc));
        assert_eq!(request.oflags, vec![OFlag::Post, OFlag::Viqc]);
        assert_eq!(request.stp_type, Some(StpType::CancelBoth));
        assert_eq!(request.userref, Some(7));
        assert!(request.validate);
        request.validate().unwrap();
    }

    /// Kraken's order types are kebab-case words, matched as written.
    #[test]
    fn an_order_type_is_matched_exactly() {
        assert!(
            refusal(&["buy", "XBTUSD", "1", "--type", "LIMIT"])
                .contains("--type \"LIMIT\" is not one of")
        );
        assert!(
            refusal(&["buy", "XBTUSD", "1", "--type", "bogus"])
                .contains("--type \"bogus\" is not one of")
        );
    }

    #[test]
    fn an_unknown_token_names_its_flag() {
        for (args, needle) in [
            (
                &[
                    "buy",
                    "XBTUSD",
                    "1",
                    "--type",
                    "stop-loss",
                    "--price",
                    "1",
                    "--trigger",
                    "las",
                ][..],
                "--trigger \"las\"",
            ),
            (
                &[
                    "buy",
                    "XBTUSD",
                    "1",
                    "--price",
                    "1",
                    "--oflags",
                    "post,psot",
                ],
                "--oflags \"psot\"",
            ),
            (
                &[
                    "buy",
                    "XBTUSD",
                    "1",
                    "--price",
                    "1",
                    "--stptype",
                    "cancel_newest",
                ],
                "--stptype \"cancel_newest\"",
            ),
            (
                &[
                    "buy",
                    "XBTUSD",
                    "1",
                    "--price",
                    "1",
                    "--cl-ord-id",
                    "nineteen-characters",
                ],
                "--cl-ord-id \"nineteen-characters\"",
            ),
        ] {
            let refused = refusal(args);
            assert!(refused.contains(needle), "{args:?}: {refused}");
        }
    }

    #[test]
    fn a_second_close_price_alone_names_the_missing_close_type() {
        assert!(
            refusal(&["buy", "XBTUSD", "1", "--price", "1", "--close-price2", "2"])
                .contains("close_ordertype is required")
        );
    }

    #[test]
    fn a_close_leg_needs_its_type_and_its_price() {
        assert!(
            refusal(&["buy", "XBTUSD", "1", "--price", "1", "--close-price", "2"])
                .contains("close_ordertype is required")
        );
        assert!(
            refusal(&[
                "buy",
                "XBTUSD",
                "1",
                "--price",
                "1",
                "--close-ordertype",
                "limit"
            ])
            .contains("--close-price is required")
        );
        let request = trade(&[
            "buy",
            "XBTUSD",
            "1",
            "--price",
            "1",
            "--close-ordertype",
            "limit",
            "--close-price",
            "+5",
        ])
        .unwrap();
        assert_eq!(
            request
                .conditional_close
                .map(|close| close.price.to_rest_form())
                .as_deref(),
            Some("+5")
        );
    }

    /// An unknown command must fail to decode rather than arrive
    /// half-understood — a gate that cannot read a proposal has to deny it,
    /// and that only works if `serde` refuses instead of yielding a partial
    /// value.
    #[test]
    fn an_unknown_command_fails_to_decode() {
        serde_json::from_str::<OrderCommand>(r#"{"teleport":{"pair":"BTCUSD"}}"#)
            .expect_err("an unknown variant must not decode");
    }

    fn amend(args: &[&str]) -> Result<OrderRef, InvalidRequest> {
        let OrderCommand::Amend(amend) = parse(args) else {
            panic!("fixture is an amend");
        };
        OrderRef::try_from(&amend)
    }

    fn cancel(args: &[&str]) -> Result<CancelTarget, InvalidRequest> {
        let OrderCommand::Cancel(cancel) = parse(args) else {
            panic!("fixture is a cancel");
        };
        CancelTarget::try_from(&cancel)
    }

    #[test]
    fn an_amend_needs_one_order_id() {
        let none = amend(&["amend"]).unwrap_err().to_string();
        assert!(
            none.contains("Either --txid or --cl-ord-id is required"),
            "{none}"
        );
        let both = amend(&["amend", "--txid", "OXXXXX", "--cl-ord-id", "my-id"])
            .unwrap_err()
            .to_string();
        assert!(both.contains("Only one of --txid or --cl-ord-id"), "{both}");
    }

    #[test]
    fn an_amend_names_its_order_by_either_id() {
        assert_eq!(
            amend(&["amend", "--txid", "OXXXXX"]).unwrap(),
            OrderRef::Txid(TxId::new("OXXXXX"))
        );
        assert_eq!(
            amend(&["amend", "--cl-ord-id", "my-id"]).unwrap(),
            OrderRef::ClientOrderId("my-id".into())
        );
    }

    #[test]
    fn a_cancel_names_txids_or_a_client_order_id_but_not_both() {
        let none = cancel(&["cancel"]).unwrap_err().to_string();
        assert_eq!(none, "Provide txid(s) or --cl-ord-id to cancel");
        let both = cancel(&["cancel", "OA", "--cl-ord-id", "c1"])
            .unwrap_err()
            .to_string();
        assert_eq!(both, "Provide either txid(s) or --cl-ord-id, not both");
    }

    /// Regression: `order cancel -7` was read as an unknown flag, unlike
    /// `cancel-batch -7 -42`.
    #[test]
    fn a_negative_userref_is_a_cancel_id_not_a_flag() {
        assert_eq!(
            cancel(&["cancel", "-7"]).unwrap(),
            CancelTarget::Txids(TxIds::try_from(vec!["-7".to_owned()]).unwrap())
        );
    }

    /// A list of separators names no txid: refused before any venue call.
    #[test]
    fn a_cancel_of_only_separators_is_refused() {
        assert!(cancel(&["cancel", ","]).is_err());
    }
}
