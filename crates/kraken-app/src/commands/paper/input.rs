//! A paper command's input in the engine's types, and the audit entry each
//! command leaves on the journal.

use crate::errors::{KrakenError, Result};
use kraken_contract::paper::{
    Buy, Cancel, CancelAll, History, OrderRequest, Orders, PaperTradeCommand, Sell,
};
use kraken_core::OrderSide;
use kraken_paper::spot::{self, CommandEntry, OrderKind, PaperOrderType};
use kraken_types::{
    VenuePair,
    trade::{OrderType, Price, rules::validate_market_price},
};
use rust_decimal::Decimal;

/// A spot paper order as the user expressed it, before parsing or validation:
/// the one request both the paper verbs and the mode-routed order verbs build.
pub(crate) struct RoutedOrder<'a> {
    pub(crate) side: OrderSide,
    pub(crate) pair: &'a str,
    pub(crate) volume: Decimal,
    pub(crate) order_type: &'a str,
    pub(crate) price: Option<Decimal>,
    /// Rationale to record in the session's decision log, if given.
    pub(crate) reason: Option<&'a str>,
}

/// A free function rather than `From`: `OrderRequest` is `kraken_contract`'s.
pub(super) fn paper_request(order: &OrderRequest, side: OrderSide) -> RoutedOrder<'_> {
    RoutedOrder {
        side,
        pair: &order.pair,
        volume: order.volume.into(),
        order_type: &order.r#type,
        price: order.price.map(Into::into),
        reason: order.reason.as_deref(),
    }
}

/// The engine's request, refused before the journal opens in the order the
/// verbs always have: pair policy, order type, pair, then price. Placing and
/// `--validate` share it, so a dry run refuses what the real call would.
pub(super) fn engine_request(
    order: &RoutedOrder<'_>,
    policy: Option<&kraken_workspace::WorkspaceManifest>,
) -> Result<spot::OrderRequest> {
    let pair = order.pair.parse::<VenuePair>();
    if let Some(manifest) = policy {
        // In the engine's own pair grammar, so the check can never disagree
        // with fills.
        let symbol = pair.as_ref().map_err(Clone::clone)?.symbol();
        kraken_workspace::policy::ensure_pair_allowed(manifest, symbol.as_str())?;
    }
    let order_type = order.order_type.parse::<PaperOrderType>()?;
    let pair = pair?;
    let kind = match order_type {
        PaperOrderType::Market => {
            // A market order fills at the touch; a price it names would be
            // journaled as if it had been honoured.
            validate_market_price(OrderType::Market, order.price.map(Price::Absolute).as_ref())?;
            OrderKind::Market
        }
        PaperOrderType::Limit => OrderKind::Limit {
            price: order
                .price
                .ok_or_else(|| KrakenError::Validation("Limit orders require --price".into()))?,
        },
    };
    Ok(spot::OrderRequest {
        side: order.side,
        pair,
        volume: order.volume,
        kind,
    })
}

/// The audit entry for a command, prefilled from its typed args. The explicit
/// per-variant match is the structural allowlist: only these named fields can
/// ever reach the log, and free text (`--reason`) is deliberately not among
/// them.
pub(super) fn entry_for(cmd: &PaperTradeCommand) -> CommandEntry {
    match cmd {
        PaperTradeCommand::Buy(Buy { trade }) => trade_entry(trade, OrderSide::Buy),
        PaperTradeCommand::Sell(Sell { trade }) => trade_entry(trade, OrderSide::Sell),
        PaperTradeCommand::Cancel(Cancel { order_id }) => CommandEntry {
            order_id: Some(order_id.clone()),
            ..named("cancel")
        },
        PaperTradeCommand::CancelAll(CancelAll {}) => named("cancel_all"),
        PaperTradeCommand::Orders(Orders {}) => named("orders"),
        PaperTradeCommand::History(History {}) => named("history"),
    }
}

/// The audit entry for a buy/sell, side bound explicitly at the variant arm so
/// no future trade-like variant can inherit a guessed side.
fn trade_entry(trade: &OrderRequest, side: OrderSide) -> CommandEntry {
    // `..` skips exactly one field: `reason`, the free text kept off the log
    // by design.
    let OrderRequest {
        pair,
        volume,
        r#type,
        price,
        ..
    } = trade;
    CommandEntry {
        name: side.to_string(),
        pair: Some(pair.to_uppercase()),
        side: Some(side),
        volume: Some((*volume).into()),
        order_type: Some(r#type.to_lowercase()),
        price: price.map(Into::into),
        ..CommandEntry::default()
    }
}

/// The routed verbs' audit entry: the same fields a paper buy/sell records.
pub(super) fn routed_entry(order: &RoutedOrder<'_>) -> CommandEntry {
    CommandEntry {
        name: order.side.to_string(),
        pair: Some(order.pair.to_uppercase()),
        side: Some(order.side),
        volume: Some(order.volume),
        order_type: Some(order.order_type.to_lowercase()),
        price: order.price,
        ..CommandEntry::default()
    }
}

pub(super) fn named(name: &str) -> CommandEntry {
    CommandEntry {
        name: name.into(),
        ..CommandEntry::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routed<'a>(order_type: &'a str, price: Option<Decimal>) -> RoutedOrder<'a> {
        RoutedOrder {
            side: OrderSide::Buy,
            pair: "BTCUSD",
            volume: Decimal::ONE,
            order_type,
            price,
            reason: None,
        }
    }

    /// A limit without a price, and a market order naming one, are refused
    /// with their pinned texts on both the place and the `--validate` path.
    #[test]
    fn a_price_must_match_its_order_kind() {
        let limit = engine_request(&routed("limit", None), None).unwrap_err();
        assert_eq!(
            limit.to_string(),
            "Validation error: Limit orders require --price"
        );
        let market = engine_request(&routed("market", Some(Decimal::from(50_000))), None);
        assert!(
            matches!(market, Err(KrakenError::Validation(_))),
            "{market:?}"
        );
    }

    #[test]
    fn audit_entry_side_matches_the_variant() {
        // Regression: the side was once inferred as "sell" for any non-Buy
        // variant; it is now bound at each variant arm. The lowercase tokens
        // are the journal contract.
        let trade = || OrderRequest {
            pair: "BTCUSD".into(),
            volume: "0.5".parse().unwrap(),
            r#type: "market".into(),
            price: None,
            reason: None,
        };
        let buy = entry_for(&PaperTradeCommand::Buy(Buy { trade: trade() }));
        assert_eq!(buy.side, Some(OrderSide::Buy));
        assert_eq!(buy.name, "buy");
        let sell = entry_for(&PaperTradeCommand::Sell(Sell { trade: trade() }));
        assert_eq!(sell.side, Some(OrderSide::Sell));
        assert_eq!(sell.name, "sell");
    }

    /// The journal echoes what was asked, in the casing it always has, even
    /// when the request never parses: the audit trail records refusals too.
    #[test]
    fn an_entry_echoes_an_unparseable_request() {
        let entry = entry_for(&PaperTradeCommand::Buy(Buy {
            trade: OrderRequest {
                pair: "nope/usd".into(),
                volume: "1".parse().unwrap(),
                r#type: "STOP".into(),
                price: None,
                reason: Some("kept off the log".into()),
            },
        }));
        assert_eq!(entry.pair.as_deref(), Some("NOPE/USD"));
        assert_eq!(entry.order_type.as_deref(), Some("stop"));
    }
}
