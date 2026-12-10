//! The `kraken ws` command surface and dispatch.

use crate::error::InvalidRequest;
use clap::{Args, Subcommand};

/// Kraken caps the dead man's switch timeout below one day.
const MAX_CANCEL_AFTER_SECS: u64 = 86_400;

/// Kraken bounds `batch_add` to 2–15 orders per request.
const BATCH_ADD_ORDERS: std::ops::RangeInclusive<usize> = 2..=15;

use kraken_core::{
    AddOrderParams, AmendOrderParams, BatchAddParams, BatchCancelParams, BatchOrderParams,
    BookDepth, CancelAllOrdersAfterParams, CancelOrderParams, EventTrigger, FeePreference,
    Level3Depth, OhlcInterval, OrderSide, OrderType, PriceType, StpType, TimeInForce,
    TriggerReference, Triggers, Users, WsSubscription,
};
use kraken_types::{
    Amount,
    trade::{CancelOrderBatchRequest, CancelTarget, Price, PriceUnit, rules},
};
use rust_decimal::Decimal;

/// The two WS v2 command families, flattened so the CLI surface stays one flat
/// list of subcommands. The split is the routing: which family a command joins
/// decides its driver.
// One value exists per process, parsed once and dispatched immediately, so the size gap
// between the fat order variants and the unit ones costs nothing worth boxing for.
#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[allow(clippy::large_enum_variant)]
pub enum WsCommand {
    /// Streaming channel subscriptions.
    #[command(flatten)]
    Channel(ChannelCommand),
    /// One-shot request/response methods.
    #[command(flatten)]
    Method(MethodCommand),
}

/// The subscription half of the surface — every variant converts infallibly
/// into the [`WsSubscription`] it streams.
#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ChannelCommand {
    /// Stream live ticker updates.
    Ticker(Ticker),
    /// Stream live trades.
    Trades(Trades),
    /// Stream order book updates.
    Book(Book),
    /// Stream OHLC candle updates.
    Ohlc(Ohlc),
    /// Stream instrument metadata updates.
    Instrument(Instrument),
    /// Stream trade executions (auth required).
    Executions(Executions),
    /// Stream balance updates (auth required).
    Balances(Balances),
    /// Stream Level 3 order book (auth required).
    Level3(Level3),
}

/// The request/response half of the surface — every variant converts (fallibly)
/// into the typed params of the WS v2 method it invokes.
// See `WsCommand`: one short-lived value per process, not worth boxing.
#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[allow(clippy::large_enum_variant)]
pub enum MethodCommand {
    /// Place a new order via WebSocket (auth required).
    AddOrder(AddOrder),
    /// Amend an existing order via WebSocket (auth required).
    /// Provide --order-id or --cl-ord-id to identify the order.
    AmendOrder(AmendOrder),
    /// Cancel one or more orders via WebSocket (auth required).
    CancelOrder(CancelOrder),
    /// Cancel all open orders via WebSocket (auth required).
    CancelAll(CancelAll),
    /// Dead man's switch: cancel all orders after timeout (auth required).
    CancelAfter(CancelAfter),
    /// Batch add orders via WebSocket (2-15 orders, single pair, auth
    /// required).
    BatchAdd(BatchAdd),
    /// Batch cancel orders via WebSocket (2 to 50 distinct ids, auth
    /// required).
    BatchCancel(BatchCancel),
    /// Verify the connection with an application-level ping/pong.
    Ping(Ping),
}

// Takes no arguments; a struct rather than a unit variant so every leaf of the
// tree has a type the tool surface can classify.
#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CancelAll {}

// Takes no arguments; see `CancelAll`.
#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Ping {}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Ticker {
    /// Trading pairs.
    #[arg(required = true, num_args = 1..)]
    pub pairs: Vec<String>,
    /// Event trigger: trades (default) or bbo.
    #[arg(long)]
    pub event_trigger: Option<EventTrigger>,
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Trades {
    /// Trading pairs.
    #[arg(required = true, num_args = 1..)]
    pub pairs: Vec<String>,
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Book {
    /// Trading pairs.
    #[arg(required = true, num_args = 1..)]
    pub pairs: Vec<String>,
    /// Book depth (10, 25, 100, 500, 1000).
    #[arg(long, default_value = "10")]
    #[serde(default)]
    pub depth: BookDepth,
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Ohlc {
    /// Trading pairs.
    #[arg(required = true, num_args = 1..)]
    pub pairs: Vec<String>,
    /// Candle interval in minutes (1, 5, 15, 30, 60, 240, 1440, 10080, 21600).
    #[arg(long, default_value = "1")]
    #[serde(default)]
    pub interval: OhlcInterval,
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Instrument {
    /// Trading pairs (omit for all instruments).
    #[arg(num_args = 0..)]
    #[serde(default)]
    pub pairs: Vec<String>,
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Executions {
    /// Include last 50 trade fills in snapshot.
    #[arg(long)]
    pub snap_trades: Option<bool>,
    /// Include open orders in snapshot (default: true).
    #[arg(long)]
    pub snap_orders: Option<bool>,
    /// Stream all status transitions (default: true). When false, only
    /// open/close transitions.
    #[arg(long)]
    pub order_status: Option<bool>,
    /// Display xstocks in terms of underlying equity (default: true).
    #[arg(long)]
    pub rebased: Option<bool>,
    /// Include rate-limit counter in stream.
    #[arg(long)]
    pub ratecounter: Option<bool>,
    /// Stream events for master and subaccounts (pass "all").
    #[arg(long)]
    pub users: Option<Users>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Balances {
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
    /// Display xstocks in terms of underlying equity (default: true).
    #[arg(long)]
    pub rebased: Option<bool>,
    /// Stream events for master and subaccounts (pass "all").
    #[arg(long)]
    pub users: Option<Users>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Level3 {
    /// Trading pairs.
    #[arg(required = true, num_args = 1..)]
    pub pairs: Vec<String>,
    /// Number of price levels per side (10, 100, 1000).
    #[arg(long)]
    pub depth: Option<Level3Depth>,
    /// Request a snapshot on subscribe (default: true).
    #[arg(long)]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct AddOrder {
    /// Order type: limit, market, iceberg, stop-loss, stop-loss-limit,
    /// take-profit, take-profit-limit, trailing-stop, trailing-stop-limit,
    /// settle-position.
    #[arg(long, ignore_case = true)]
    pub order_type: OrderType,
    /// OrderSide: buy or sell.
    #[arg(long, ignore_case = true)]
    pub side: OrderSide,
    /// Order quantity in base asset (mutually exclusive with --cash-order-qty).
    #[arg(long)]
    pub order_qty: Option<Amount>,
    /// Trading pair symbol (e.g. BTC/USD).
    #[arg(long)]
    pub symbol: String,
    /// Limit price: absolute (50000), or relative to the last trade as
    /// +10/-10 or +1.5%/-2%.
    #[arg(long, allow_hyphen_values = true)]
    pub limit_price: Option<Price>,
    /// Time-in-force: gtc (default), gtd, ioc, fok.
    #[arg(long, ignore_case = true)]
    pub time_in_force: Option<TimeInForce>,
    /// Fund on margin.
    #[arg(long)]
    #[serde(default)]
    pub margin: bool,
    /// Post-only order.
    #[arg(long)]
    #[serde(default)]
    pub post_only: bool,
    /// Reduce-only order.
    #[arg(long)]
    #[serde(default)]
    pub reduce_only: bool,
    /// Trigger reference price: last or index.
    #[arg(long, ignore_case = true)]
    pub trigger_reference: Option<TriggerReference>,
    /// Trigger price, in --limit-price's forms.
    #[arg(long, allow_hyphen_values = true)]
    pub trigger_price: Option<Price>,
    /// Effective time (RFC3339).
    #[arg(long)]
    pub effective_time: Option<String>,
    /// Expire time (RFC3339, for GTD orders).
    #[arg(long)]
    pub expire_time: Option<String>,
    /// Deadline (RFC3339, 500ms-60s from now).
    #[arg(long)]
    pub deadline: Option<String>,
    /// Client order ID.
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    /// Numeric client order reference, 0 to 2147483647: Kraken's WebSocket
    /// API refuses a negative or larger one.
    #[arg(long, allow_hyphen_values = true)]
    pub order_userref: Option<kraken_core::OrderUserref>,
    /// Order volume in quote currency (buy market orders without margin).
    #[arg(long)]
    pub cash_order_qty: Option<Amount>,
    /// Display quantity for iceberg orders.
    #[arg(long)]
    pub display_qty: Option<Amount>,
    /// Fee preference: base or quote.
    #[arg(long, ignore_case = true)]
    pub fee_preference: Option<FeePreference>,
    /// Self-trade prevention: cancel_newest, cancel_oldest, cancel_both.
    #[arg(long, ignore_case = true)]
    pub stp_type: Option<StpType>,
    /// Sub-account/trader ID for granular STP (institutional accounts).
    #[arg(long)]
    pub sender_sub_id: Option<String>,
    /// Validate only, do not submit.
    #[arg(long)]
    #[serde(default)]
    pub validate: bool,
}

#[derive(Debug, Default, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct AmendOrder {
    /// Kraken order ID (required unless --cl-ord-id is given).
    #[arg(long)]
    pub order_id: Option<String>,
    /// New order quantity.
    #[arg(long)]
    pub order_qty: Option<Amount>,
    /// New limit price: absolute, or relative as +10/-10 or +1.5%/-2%.
    #[arg(long, allow_hyphen_values = true)]
    pub limit_price: Option<Price>,
    /// New trigger price (triggered order types), in --limit-price's forms.
    #[arg(long, allow_hyphen_values = true)]
    pub trigger_price: Option<Price>,
    /// Reject the amend if the new limit price cannot post passively.
    #[arg(long)]
    #[serde(default)]
    pub post_only: bool,
    /// New display quantity (iceberg).
    #[arg(long)]
    pub display_qty: Option<Amount>,
    /// Deadline (RFC3339).
    #[arg(long)]
    pub deadline: Option<String>,
    /// Client order ID (alternative to --order-id).
    #[arg(long)]
    pub cl_ord_id: Option<String>,
    /// Symbol (required for non-crypto pairs).
    #[arg(long)]
    pub symbol: Option<String>,
}

#[derive(Debug, Default, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CancelOrder {
    /// Kraken order IDs to cancel.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub order_id: Vec<String>,
    /// Client order IDs to cancel.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub cl_ord_id: Vec<String>,
    /// Numeric client order refs to cancel (signed 32-bit, per the API).
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub order_userref: Vec<i32>,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CancelAfter {
    /// Timeout in seconds (0 to disable, must be < 86400).
    pub timeout: u64,
}

#[derive(Debug, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct BatchAdd {
    /// Trading pair symbol (e.g. BTC/USD).
    #[arg(long)]
    pub symbol: String,
    /// Orders as JSON array (see Kraken WS V2 batch_add docs for schema).
    #[arg(long)]
    pub orders: String,
    /// Validate only, do not submit.
    #[arg(long)]
    #[serde(default)]
    pub validate: bool,
    /// Deadline (RFC3339).
    #[arg(long)]
    pub deadline: Option<String>,
}

#[derive(Debug, Default, Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct BatchCancel {
    /// Order IDs or user refs to cancel; a comma list counts as several
    /// (required). Give a negative userref its own argument (`--orders OABC -7
    /// -42`).
    #[arg(long, num_args = 1.., required = true, allow_negative_numbers = true)]
    pub orders: Vec<String>,
    /// Additional client order IDs to cancel, counted with the order IDs.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub cl_ord_id: Vec<String>,
}

impl From<Ticker> for WsSubscription {
    fn from(args: Ticker) -> Self {
        let Ticker {
            pairs,
            event_trigger,
            snapshot,
        } = args;
        WsSubscription::Ticker {
            symbol: pairs,
            event_trigger,
            snapshot,
        }
    }
}

impl From<Trades> for WsSubscription {
    fn from(args: Trades) -> Self {
        let Trades { pairs, snapshot } = args;
        WsSubscription::Trade {
            symbol: pairs,
            snapshot,
        }
    }
}

impl From<Book> for WsSubscription {
    fn from(args: Book) -> Self {
        let Book {
            pairs,
            depth,
            snapshot,
        } = args;
        WsSubscription::Book {
            symbol: pairs,
            depth,
            snapshot,
        }
    }
}

impl From<Ohlc> for WsSubscription {
    fn from(args: Ohlc) -> Self {
        let Ohlc {
            pairs,
            interval,
            snapshot,
        } = args;
        WsSubscription::Ohlc {
            symbol: pairs,
            interval,
            snapshot,
        }
    }
}

impl From<Instrument> for WsSubscription {
    fn from(args: Instrument) -> Self {
        let Instrument { pairs, snapshot } = args;
        WsSubscription::Instrument {
            symbol: pairs,
            snapshot,
        }
    }
}

impl From<Executions> for WsSubscription {
    fn from(args: Executions) -> Self {
        let Executions {
            snap_trades,
            snap_orders,
            order_status,
            rebased,
            ratecounter,
            users,
        } = args;
        WsSubscription::Executions {
            snap_trades,
            snap_orders,
            order_status,
            rebased,
            ratecounter,
            users,
        }
    }
}

impl From<Balances> for WsSubscription {
    fn from(args: Balances) -> Self {
        let Balances {
            snapshot,
            rebased,
            users,
        } = args;
        WsSubscription::Balances {
            snapshot,
            rebased,
            users,
        }
    }
}

impl From<Level3> for WsSubscription {
    fn from(args: Level3) -> Self {
        let Level3 {
            pairs,
            depth,
            snapshot,
        } = args;
        WsSubscription::Level3 {
            symbol: pairs,
            depth,
            snapshot,
        }
    }
}

impl From<ChannelCommand> for WsSubscription {
    fn from(cmd: ChannelCommand) -> Self {
        match cmd {
            ChannelCommand::Ticker(args) => args.into(),
            ChannelCommand::Trades(args) => args.into(),
            ChannelCommand::Book(args) => args.into(),
            ChannelCommand::Ohlc(args) => args.into(),
            ChannelCommand::Instrument(args) => args.into(),
            ChannelCommand::Executions(args) => args.into(),
            ChannelCommand::Balances(args) => args.into(),
            ChannelCommand::Level3(args) => args.into(),
        }
    }
}

impl TryFrom<AddOrder> for AddOrderParams {
    type Error = InvalidRequest;

    fn try_from(args: AddOrder) -> Result<Self, Self::Error> {
        let AddOrder {
            order_type,
            side,
            order_qty,
            symbol,
            limit_price,
            time_in_force,
            margin,
            post_only,
            reduce_only,
            trigger_reference,
            trigger_price,
            effective_time,
            expire_time,
            deadline,
            cl_ord_id,
            order_userref,
            cash_order_qty,
            display_qty,
            fee_preference,
            stp_type,
            sender_sub_id,
            validate,
        } = args;
        order_qty_rule(order_qty, cash_order_qty, order_type, side)?;
        order_type_rule(
            order_type,
            limit_price.as_ref(),
            trigger_price.is_some(),
            display_qty,
        )?;
        let (limit_price, limit_price_type) = ws_price(limit_price);
        Ok(AddOrderParams {
            order_type,
            side,
            symbol,
            order_qty: order_qty.map(Into::into),
            cash_order_qty: cash_order_qty.map(Into::into),
            limit_price,
            limit_price_type,
            time_in_force,
            // Wire defaults are false; send Some(true) only when the flag is
            // set so unset flags stay off the frame.
            margin: margin.then_some(true),
            post_only: post_only.then_some(true),
            reduce_only: reduce_only.then_some(true),
            // No CLI flags yet: conditional closes and no_mpp ride the --orders JSON
            // path (batch_add) or an SDK-constructed params value, not add-order args.
            no_mpp: None,
            triggers: triggers(trigger_reference, trigger_price)?,
            conditional: None,
            effective_time,
            expire_time,
            deadline,
            cl_ord_id,
            order_userref,
            display_qty: display_qty.map(Into::into),
            fee_preference,
            stp_type,
            sender_sub_id,
            validate: validate.then_some(true),
        })
    }
}

impl TryFrom<AmendOrder> for AmendOrderParams {
    type Error = InvalidRequest;

    fn try_from(args: AmendOrder) -> Result<Self, Self::Error> {
        let AmendOrder {
            order_id,
            order_qty,
            limit_price,
            trigger_price,
            post_only,
            display_qty,
            deadline,
            cl_ord_id,
            symbol,
        } = args;
        if order_id.is_none() && cl_ord_id.is_none() {
            return Err(InvalidRequest::new(
                "Either --order-id or --cl-ord-id is required for amend-order",
            ));
        }
        let (limit_price, limit_price_type) = ws_price(limit_price);
        let (trigger_price, trigger_price_type) = ws_price(trigger_price);
        Ok(AmendOrderParams {
            order_id,
            cl_ord_id,
            order_qty: order_qty.map(Into::into),
            display_qty: display_qty.map(Into::into),
            limit_price,
            limit_price_type,
            post_only: post_only.then_some(true),
            trigger_price,
            trigger_price_type,
            deadline,
            symbol,
        })
    }
}

impl TryFrom<CancelOrder> for CancelOrderParams {
    type Error = InvalidRequest;

    /// Exactly one identifier kind, with at least one value — clap cannot see
    /// across the three lists, and the v2 contract forbids mixing them in
    /// one request.
    fn try_from(args: CancelOrder) -> Result<Self, Self::Error> {
        let CancelOrder {
            order_id,
            cl_ord_id,
            order_userref,
        } = args;
        match (
            order_id.is_empty(),
            cl_ord_id.is_empty(),
            order_userref.is_empty(),
        ) {
            (false, true, true) => Ok(CancelOrderParams::OrderIds { order_id }),
            (true, false, true) => Ok(CancelOrderParams::ClOrdIds { cl_ord_id }),
            (true, true, false) => Ok(CancelOrderParams::UserRefs { order_userref }),
            (true, true, true) => Err(InvalidRequest::new(
                "At least one --order-id, --cl-ord-id, or --order-userref is required",
            )),
            _ => Err(InvalidRequest::new(
                "--order-id, --cl-ord-id, and --order-userref are mutually exclusive",
            )),
        }
    }
}

impl TryFrom<CancelAfter> for CancelAllOrdersAfterParams {
    type Error = InvalidRequest;

    fn try_from(args: CancelAfter) -> Result<Self, Self::Error> {
        let CancelAfter { timeout } = args;
        if timeout >= MAX_CANCEL_AFTER_SECS {
            return Err(InvalidRequest::new(format!(
                "Timeout must be < {MAX_CANCEL_AFTER_SECS} seconds"
            )));
        }
        Ok(CancelAllOrdersAfterParams { timeout })
    }
}

impl TryFrom<BatchAdd> for BatchAddParams {
    type Error = InvalidRequest;

    /// Parses the `--orders` JSON array and enforces Kraken's batch bound.
    fn try_from(args: BatchAdd) -> Result<Self, Self::Error> {
        let BatchAdd {
            symbol,
            orders,
            validate,
            deadline,
        } = args;
        let orders: Vec<BatchOrderParams> = serde_json::from_str(&orders)
            .map_err(|e| InvalidRequest::new(format!("Invalid orders JSON: {e}")))?;
        if !BATCH_ADD_ORDERS.contains(&orders.len()) {
            return Err(InvalidRequest::new(format!(
                "Batch requires {}-{} orders, got {}",
                BATCH_ADD_ORDERS.start(),
                BATCH_ADD_ORDERS.end(),
                orders.len()
            )));
        }
        Ok(BatchAddParams {
            symbol,
            orders,
            validate: validate.then_some(true),
            deadline,
        })
    }
}

impl TryFrom<BatchCancel> for BatchCancelParams {
    type Error = InvalidRequest;

    /// Kraken's batch rule, the one `order cancel-batch` checks.
    fn try_from(args: BatchCancel) -> Result<Self, Self::Error> {
        let BatchCancel { orders, cl_ord_id } = args;
        let targets = CancelTarget::listed(&orders).collect::<Result<Vec<_>, _>>()?;
        let (targets, cl_ord_id) = CancelOrderBatchRequest::new(targets, cl_ord_id)?.into_parts();
        Ok(BatchCancelParams {
            orders: targets.iter().map(ToString::to_string).collect(),
            cl_ord_id,
        })
    }
}

/// Cross-field quantity rules clap cannot express: exactly one of `--order-qty`
/// / `--cash-order-qty`, and the cash form only on market buys (the only shape
/// Kraken accepts it for).
fn order_qty_rule(
    order_qty: Option<Amount>,
    cash_order_qty: Option<Amount>,
    order_type: OrderType,
    side: OrderSide,
) -> Result<(), InvalidRequest> {
    match (order_qty, cash_order_qty) {
        (Some(_), Some(_)) => Err(InvalidRequest::new(
            "--order-qty and --cash-order-qty are mutually exclusive",
        )),
        (None, None) => Err(InvalidRequest::new(
            "Either --order-qty or --cash-order-qty is required",
        )),
        (None, Some(_)) if order_type != OrderType::Market || side != OrderSide::Buy => Err(
            InvalidRequest::new("--cash-order-qty is only available for market buy orders"),
        ),
        _ => Ok(()),
    }
}

/// kraken-types' trade rules on what an order type can carry: no limit price on
/// a market order, a trigger only on a triggered type, a display quantity only
/// on an iceberg, which needs one.
fn order_type_rule(
    order_type: OrderType,
    limit_price: Option<&Price>,
    has_trigger: bool,
    display_qty: Option<Amount>,
) -> Result<(), InvalidRequest> {
    rules::validate_market_price(order_type, limit_price)
        .and_then(|()| rules::validate_trigger(order_type, has_trigger))
        .and_then(|()| rules::validate_display_vol(order_type, display_qty.map(Into::into)))
        .map_err(Into::into)
}

/// The WS value and `price_type` of a price, as the SDK's `to_ws()` pairs
/// them. An absolute price leaves the type unset: `static` is Kraken's default,
/// so the frame stays as it always was.
fn ws_price(price: Option<Price>) -> (Option<Decimal>, Option<PriceType>) {
    match price {
        None => (None, None),
        Some(Price::Absolute(value)) => (Some(value), None),
        Some(Price::Offset {
            unit: PriceUnit::Quote,
            value,
        }) => (Some(value), Some(PriceType::Quote)),
        Some(Price::Offset {
            unit: PriceUnit::Percent,
            value,
        }) => (Some(value), Some(PriceType::Pct)),
    }
}

/// Fold the trigger flags into one wire object, or `None` when none was given
/// so the frame carries no `triggers` key at all. `--trigger-price` anchors the
/// group: a reference without it would ship a priceless trigger the server
/// bounces.
fn triggers(
    reference: Option<TriggerReference>,
    price: Option<Price>,
) -> Result<Option<Triggers>, InvalidRequest> {
    match ws_price(price) {
        (Some(price), price_type) => Ok(Some(Triggers {
            reference,
            price,
            price_type,
        })),
        (None, _) if reference.is_some() => Err(InvalidRequest::new(
            "--trigger-reference requires --trigger-price",
        )),
        (None, _) => Ok(None),
    }
}

crate::tools! {
    /// The `kraken streaming ws cmd channel` commands.
    fn streaming_ws_cmd_channel in ["streaming", "ws", "cmd", "channel"] of ChannelCommand {
        Ticker     as "ticker"     => Websocket, ReadOnly, None, Stream
            example "kraken ws ticker BTC/USD ETH/USD";
        Trades     as "trades"     => Websocket, ReadOnly, None, Stream
            example "kraken ws trades BTC/USD";
        Book       as "book"       => Websocket, ReadOnly, None, Stream
            example "kraken ws book BTC/USD --depth 25";
        Ohlc       as "ohlc"       => Websocket, ReadOnly, None, Stream
            example "kraken ws ohlc BTC/USD --interval 5";
        Instrument as "instrument" => Websocket, ReadOnly, None, Stream
            example "kraken ws instrument BTC/USD";
        Executions as "executions" => Websocket, ReadOnly, Spot, Stream
            example "kraken ws executions";
        Balances   as "balances"   => Websocket, ReadOnly, Spot, Stream
            example "kraken ws balances";
        Level3     as "level3"     => Websocket, ReadOnly, Spot, Stream
            example "kraken ws level3 BTC/USD";
    }
}

crate::tools! {
    /// The `kraken streaming ws cmd method` commands.
    fn streaming_ws_cmd_method in ["streaming", "ws", "cmd", "method"] of MethodCommand {
        AddOrder    as "add-order"    => Websocket, Dangerous, Spot, Stream
            example "kraken ws add-order --order-type limit --side buy --symbol BTC/USD --order-qty 0.001 --limit-price 50000";
        AmendOrder  as "amend-order"  => Websocket, Dangerous, Spot, Stream
            example "kraken ws amend-order --order-id OABC12 --limit-price 51000";
        CancelOrder as "cancel-order" => Websocket, Dangerous, Spot, Stream
            example "kraken ws cancel-order --order-id OABC12";
        CancelAll   as "cancel-all"   => Websocket, Dangerous, Spot, Stream
            example "kraken ws cancel-all";
        CancelAfter as "cancel-after" => Websocket, Dangerous, Spot, Stream
            example "kraken ws cancel-after 60";
        BatchAdd    as "batch-add"    => Websocket, Dangerous, Spot, Stream
            example "kraken ws batch-add --symbol BTC/USD --orders \"[...]\"";
        BatchCancel as "batch-cancel" => Websocket, Dangerous, Spot, Stream
            example "kraken ws batch-cancel --orders OABC12 ODEF34";
        Ping        as "ping"         => Websocket, ReadOnly,  None, Stream
            example "kraken ws ping";
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal a caller turns into a `validation` envelope, checked by the
    /// phrase the user has to act on.
    fn expect_refusal<T: std::fmt::Debug>(result: Result<T, InvalidRequest>, needle: &str) {
        match result {
            Err(err) => assert!(
                err.to_string().contains(needle),
                "expected a refusal containing {needle:?}, got {err}"
            ),
            Ok(value) => panic!("expected a refusal containing {needle:?}, got {value:?}"),
        }
    }

    #[test]
    fn order_qty_rule_requires_exactly_one_quantity() {
        let (qty, cash) = (Amount::from(1), Amount::from(100));
        expect_refusal(
            order_qty_rule(Some(qty), Some(cash), OrderType::Limit, OrderSide::Buy),
            "mutually exclusive",
        );
        expect_refusal(
            order_qty_rule(None, None, OrderType::Limit, OrderSide::Buy),
            "required",
        );
        assert!(order_qty_rule(Some(qty), None, OrderType::Limit, OrderSide::Sell).is_ok());
    }

    #[test]
    fn cash_order_qty_is_market_buy_only() {
        let cash = Amount::from(100);
        expect_refusal(
            order_qty_rule(None, Some(cash), OrderType::Limit, OrderSide::Buy),
            "market buy",
        );
        expect_refusal(
            order_qty_rule(None, Some(cash), OrderType::Market, OrderSide::Sell),
            "market buy",
        );
        assert!(order_qty_rule(None, Some(cash), OrderType::Market, OrderSide::Buy).is_ok());
    }

    #[test]
    fn triggers_fold_to_none_when_no_flag_is_given() {
        assert_eq!(triggers(None, None).expect("no flags is valid"), None);
        let price = Decimal::from(50_000);
        let some = triggers(None, Some(price.into()))
            .expect("a price alone is a valid trigger")
            .expect("a price alone builds triggers");
        assert_eq!((some.price, some.price_type), (price, None));
    }

    #[test]
    fn trigger_qualifiers_without_a_price_are_rejected() {
        expect_refusal(
            triggers(Some(TriggerReference::Last), None).map(|_| ()),
            "--trigger-price",
        );
    }

    /// `+10` is the SDK's quote offset: the frame says so in `price_type`.
    #[test]
    fn a_relative_price_rides_its_wire_price_type() {
        let price = |raw: &str| raw.parse::<Price>().unwrap();
        assert_eq!(
            ws_price(Some(price("+10"))),
            (Some(Decimal::TEN), Some(PriceType::Quote))
        );
        assert_eq!(
            ws_price(Some(price("-2%"))),
            (Some(Decimal::from(-2)), Some(PriceType::Pct))
        );
        assert_eq!(
            ws_price(Some(price("50000"))),
            (Some(Decimal::from(50_000)), None)
        );
    }

    /// A root to parse `ws add-order` flags against.
    #[derive(clap::Parser)]
    struct AddOrderCli {
        #[command(flatten)]
        args: AddOrder,
    }

    /// Bob !171: `ValueEnum` matches exactly, so each of these flags needs
    /// `ignore_case` to keep taking the upper case strum's `FromStr` took.
    #[test]
    fn add_order_enum_flags_parse_in_any_letter_case() {
        use clap::Parser as _;
        let argv = [
            "add-order",
            "--symbol",
            "BTC/USD",
            "--side",
            "BUY",
            "--order-type",
            "LIMIT",
            "--time-in-force",
            "GTC",
            "--trigger-reference",
            "LAST",
            "--fee-preference",
            "QUOTE",
            "--stp-type",
            "CANCEL_NEWEST",
        ];
        let args = AddOrderCli::try_parse_from(argv)
            .expect("upper case parses")
            .args;

        assert_eq!(args.side, OrderSide::Buy);
        assert_eq!(args.order_type, OrderType::Limit);
        assert_eq!(args.time_in_force, Some(TimeInForce::Gtc));
        assert_eq!(args.trigger_reference, Some(TriggerReference::Last));
        assert_eq!(args.fee_preference, Some(FeePreference::Quote));
        assert_eq!(args.stp_type, Some(StpType::CancelNewest));
    }

    /// A buy on BTC/USD with these flags.
    fn parsed_buy(flags: &[&str]) -> Result<AddOrder, clap::Error> {
        use clap::Parser as _;
        let argv = ["add-order", "--side", "buy", "--symbol", "BTC/USD"]
            .into_iter()
            .chain(flags.iter().copied());
        AddOrderCli::try_parse_from(argv).map(|cli| cli.args)
    }

    /// A one-BTC buy on BTC/USD with these flags added.
    fn add_order(flags: &[&str]) -> Result<AddOrderParams, InvalidRequest> {
        let flags = [&["--order-qty", "1"][..], flags].concat();
        AddOrderParams::try_from(parsed_buy(&flags).expect("fixture parses"))
    }

    /// Regression: `--order-qty 0_01` reached Kraken as `"order_qty":1`.
    #[test]
    fn a_digit_separator_in_an_order_qty_is_refused_at_the_parse() {
        let market = |qty| parsed_buy(&["--order-type", "market", "--order-qty", qty]);
        let err = market("0_01").unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation, "{err}");
        market("0.01").expect("the plain form parses");
    }

    /// Regression: `--limit-price -2%` was read as an unknown flag.
    #[test]
    fn a_negative_relative_price_is_a_value_not_a_flag() {
        let args = parsed_buy(&[
            "--order-type",
            "stop-loss-limit",
            "--order-qty",
            "1",
            "--limit-price",
            "-2%",
            "--trigger-price",
            "-10",
        ])
        .expect("negative relative prices parse");
        assert_eq!(args.limit_price, Some("-2%".parse().unwrap()));
        assert_eq!(args.trigger_price, Some("-10".parse().unwrap()));
    }

    /// Regression: Kraken refuses a negative `order_userref` on `add_order`
    /// ("must be a number_unsigned"), so the parse does too.
    #[test]
    fn a_negative_order_userref_is_refused_at_the_parse() {
        let limit = |userref: &str| {
            parsed_buy(&[
                "--order-type",
                "limit",
                "--order-qty",
                "1",
                "--limit-price",
                "1",
                &format!("--order-userref={userref}"),
            ])
        };
        let err = limit("-9").unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation, "{err}");
        limit("9").expect("an unsigned userref parses");
    }

    /// Regression: 2147483648 parsed as a `u32` and Kraken refused it
    /// (`EGeneral:Invalid arguments:userref`); `-9` as its own argument read
    /// as an unknown flag instead of naming the range.
    #[test]
    fn an_order_userref_is_held_to_kraken_s_range() {
        let limit = |userref: &str| {
            parsed_buy(&[
                "--order-type",
                "limit",
                "--order-qty",
                "1",
                "--limit-price",
                "1",
                "--order-userref",
                userref,
            ])
        };
        for refused in ["2147483648", "-9"] {
            let err = limit(refused).unwrap_err();
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::ValueValidation,
                "{refused}: {err}"
            );
            assert!(
                err.to_string().contains("from 0 to 2147483647"),
                "{refused}: {err}"
            );
        }
        let args = limit("2147483647").expect("i32::MAX is Kraken's largest userref");
        assert_eq!(args.order_userref.map(u32::from), Some(2_147_483_647));
    }

    /// A bare flag, as on REST `order --validate`.
    #[test]
    fn a_bare_validate_asks_kraken_to_check_only() {
        let params = add_order(&["--order-type", "market", "--validate"]).unwrap();
        assert_eq!(params.validate, Some(true));
    }

    /// The wire default is false, so a valued form would add nothing.
    #[test]
    fn a_valued_validate_is_refused_at_the_parse() {
        assert!(parsed_buy(&["--order-type", "market", "--validate", "true"]).is_err());
    }

    /// Regression: the frame carried a `limit_price` Kraken ignores.
    #[test]
    fn a_market_order_takes_no_limit_price() {
        expect_refusal(
            add_order(&["--order-type", "market", "--limit-price", "50000"]),
            "a market order takes no price",
        );
    }

    /// Regression: a limit order sent a `triggers` object.
    #[test]
    fn a_trigger_price_needs_a_triggered_type() {
        expect_refusal(
            add_order(&[
                "--order-type",
                "limit",
                "--limit-price",
                "50000",
                "--trigger-price",
                "49000",
            ]),
            "a trigger is only valid on stop-loss",
        );
    }

    /// Regression: a limit order sent a `display_qty`.
    #[test]
    fn a_display_qty_needs_an_iceberg() {
        expect_refusal(
            add_order(&[
                "--order-type",
                "limit",
                "--limit-price",
                "50000",
                "--display-qty",
                "0.1",
            ]),
            "a display volume is only valid on iceberg",
        );
    }

    /// `+10` and `-2%` must not reach the frame as the static prices 10 and -2.
    #[test]
    fn an_add_order_frame_types_both_relative_prices() {
        let params = add_order(&[
            "--order-type",
            "stop-loss-limit",
            "--limit-price=+10",
            "--trigger-price=-2%",
        ])
        .expect("a stop-loss-limit takes both prices");
        assert_eq!(params.limit_price_type, Some(PriceType::Quote));
        assert_eq!(
            params.triggers.and_then(|triggers| triggers.price_type),
            Some(PriceType::Pct)
        );
    }

    #[test]
    fn an_amend_frame_types_only_its_relative_price() {
        let params = AmendOrderParams::try_from(AmendOrder {
            order_id: Some("OAAA-1".into()),
            limit_price: Some("+10".parse().unwrap()),
            trigger_price: Some("50000".parse().unwrap()),
            ..AmendOrder::default()
        })
        .expect("an amend with an id converts");
        assert_eq!(params.limit_price_type, Some(PriceType::Quote));
        assert_eq!(params.trigger_price_type, None);
    }

    #[test]
    fn amend_order_requires_an_identifier() {
        expect_refusal(
            AmendOrderParams::try_from(AmendOrder::default()),
            "--order-id or --cl-ord-id",
        );
    }

    #[test]
    fn cancel_after_rejects_timeout_at_or_above_one_day() {
        expect_refusal(
            CancelAllOrdersAfterParams::try_from(CancelAfter { timeout: 86_400 }),
            "86400",
        );
    }

    #[test]
    fn cancel_after_converts_below_the_limit() {
        let params = CancelAllOrdersAfterParams::try_from(CancelAfter { timeout: 60 })
            .expect("60s is in range");
        assert_eq!(params, CancelAllOrdersAfterParams { timeout: 60 });
    }

    #[test]
    fn cancel_order_requires_at_least_one_identifier() {
        expect_refusal(
            CancelOrderParams::try_from(CancelOrder::default()),
            "At least one",
        );
    }

    fn parse_ws(argv: &[&str]) -> Result<WsCommand, clap::Error> {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            command: WsCommand,
        }
        Cli::try_parse_from(std::iter::once("kraken").chain(argv.iter().copied()))
            .map(|cli| cli.command)
    }

    fn batch_cancel_params(argv: &[&str]) -> Result<BatchCancelParams, InvalidRequest> {
        match parse_ws(argv).expect("fixture parses") {
            WsCommand::Method(MethodCommand::BatchCancel(args)) => args.try_into(),
            _ => panic!("fixture is a batch-cancel"),
        }
    }

    #[test]
    fn batch_cancel_sends_each_listed_id_once() {
        let params = batch_cancel_params(&[
            "batch-cancel",
            "--orders",
            "OA,-42",
            "OA",
            "-7",
            "--cl-ord-id",
            " c1 ",
        ])
        .unwrap();
        assert_eq!(params.orders, ["OA", "-42", "-7"]);
        assert_eq!(params.cl_ord_id, ["c1"]);
    }

    #[test]
    fn batch_cancel_counts_a_repeated_id_once() {
        expect_refusal(
            batch_cancel_params(&["batch-cancel", "--orders", "OA", "OA"]),
            "2 to 50",
        );
    }

    /// clap reads a hyphen token as a flag unless all of it is a number.
    #[test]
    fn a_negative_userref_needs_its_own_argument() {
        assert!(parse_ws(&["batch-cancel", "--orders", "-7,-42"]).is_err());
        let params =
            batch_cancel_params(&["batch-cancel", "--orders", "-7", "-42", "OABC"]).unwrap();
        assert_eq!(params.orders, ["-7", "-42", "OABC"]);
    }

    #[test]
    fn batch_add_requires_two_to_fifteen_orders() {
        let one_order = BatchAdd {
            symbol: "BTC/USD".into(),
            orders: r#"[{"order_type":"limit","side":"buy","order_qty":1,"limit_price":1}]"#.into(),
            validate: false,
            deadline: None,
        };
        expect_refusal(BatchAddParams::try_from(one_order), "2-15");
    }

    #[test]
    fn batch_add_rejects_malformed_orders_json() {
        let bad_json = BatchAdd {
            symbol: "BTC/USD".into(),
            orders: "not json".into(),
            validate: false,
            deadline: None,
        };
        expect_refusal(BatchAddParams::try_from(bad_json), "Invalid orders JSON");
    }
}
