//! Futures order entry on the signed-in account. Every call is a write and is
//! never resent after a lost reply.

mod tables;

use crate::{
    errors::{KrakenError, Result},
    venue::Venue,
};
use itertools::Itertools as _;
use kraken_contract::{
    futures::{self as args, OrderRef, OrderRequest},
    json_input::JsonInput,
    value_types::{FuturesOrderType, TrailingUnit, TriggerSignal},
};
use kraken_core::OrderSide;
use kraken_rest::futures::{
    FuturesRest, Reply,
    trading::{
        self as rest, AllCancelled, BatchPlaced, Cancelled, DeadManSwitch, Edited, FuturesOrderKind,
    },
};
use kraken_types::{OrderId, OrderReply, futures::TrailingDeviation};
use tables::OrderReceipt;

pub(crate) struct Trade(pub(super) Venue<FuturesRest>);

impl Trade {
    /// The order's arguments are checked before the key.
    pub(crate) async fn order(&self, order: OrderRequest, side: OrderSide) -> Result<OrderReceipt> {
        let request = send_order(order, side)?;
        Ok(OrderReceipt::from(self.0.sign(&request).await?))
    }

    pub(crate) async fn order_amend(
        &self,
        args: args::EditOrder,
    ) -> Result<OrderReply<OrderId, Reply<Edited>>> {
        let request = edit_order(args);
        let details: Reply<Edited> = self.0.sign(&request).await?;
        let order_id = details
            .body
            .edit_status
            .order_id
            .as_deref()
            .or(match &request.order {
                rest::FuturesOrderRef::OrderId(id) => Some(id.as_str()),
                rest::FuturesOrderRef::ClientOrderId(_) => None,
            })
            .map(OrderId::from);
        Ok(OrderReply { order_id, details })
    }

    pub(crate) async fn cancel(
        &self,
        order: OrderRef,
    ) -> Result<OrderReply<OrderId, Reply<Cancelled>>> {
        let request = match order {
            OrderRef::OrderId(id) => rest::CancelOrder::OrderId(id),
            OrderRef::ClientOrderId(id) => rest::CancelOrder::ClientOrderId(id),
        };
        let details: Reply<Cancelled> = self.0.sign(&request).await?;
        let order_id = details
            .body
            .cancel_status
            .order_id
            .as_deref()
            .or(match &request {
                rest::CancelOrder::OrderId(id) => Some(id.as_str()),
                rest::CancelOrder::ClientOrderId(_) => None,
            })
            .map(OrderId::from);
        Ok(OrderReply { order_id, details })
    }

    pub(crate) async fn cancel_all(&self, args: args::CancelAll) -> Result<Reply<AllCancelled>> {
        let request = rest::CancelAllOrders {
            symbol: args.symbol,
        };
        self.0.sign(&request).await
    }

    /// The dead man's switch; a zero timeout disarms it.
    pub(crate) async fn cancel_all_orders_after(
        &self,
        args: args::CancelAfter,
    ) -> Result<Reply<DeadManSwitch>> {
        let request = rest::CancelAllOrdersAfter {
            timeout: args.timeout,
        };
        self.0.sign(&request).await
    }

    /// Malformed or empty input is refused before the request is signed.
    pub(crate) async fn order_batch(&self, batch: &JsonInput) -> Result<Reply<BatchPlaced>> {
        let request = rest::BatchOrder {
            instructions: args::BatchOrder::decode_instructions(batch)?,
        };
        check_batch_deviations(&request.instructions)?;
        self.0.sign(&request).await
    }
}

/// A row without a unit is left to the venue, whose default the CLI does not
/// assume.
fn check_batch_deviations(batch: &[rest::BatchInstruction]) -> Result<()> {
    for instruction in batch {
        let (amount, unit) = match instruction {
            rest::BatchInstruction::Send(send) => (
                send.trailing_stop_max_deviation,
                send.trailing_stop_deviation_unit,
            ),
            rest::BatchInstruction::Edit(edit) => (
                edit.trailing_stop_max_deviation,
                edit.trailing_stop_deviation_unit,
            ),
            rest::BatchInstruction::Cancel(_) => continue,
        };
        if let (Some(amount), Some(unit)) = (amount, unit) {
            TrailingDeviation::new(amount, unit.into())?;
        }
    }
    Ok(())
}

/// The command line's order as the one [`FuturesOrderKind`] its type allows:
/// a missing price, or a price the type does not take, never reaches Kraken.
fn send_order(order: OrderRequest, side: OrderSide) -> Result<rest::SendOrder> {
    use FuturesOrderType as T;
    let OrderRequest {
        symbol,
        size,
        r#type: order_type,
        price,
        stop_price,
        trigger_signal,
        client_order_id,
        reduce_only,
        trailing_stop_max_deviation: max_deviation,
        trailing_stop_deviation_unit: unit,
    } = order;
    let refuse = |given: bool, flag: &str, valid: &[T]| -> Result<()> {
        if given && !valid.contains(&order_type) {
            return Err(KrakenError::Validation(format!(
                "{flag} is only valid for {} orders",
                valid.iter().join(", ")
            )));
        }
        Ok(())
    };
    refuse(
        price.is_some(),
        "--price",
        &[T::Limit, T::Post, T::Ioc, T::Fok, T::Stop, T::TakeProfit],
    )?;
    refuse(
        stop_price.is_some(),
        "--stop-price",
        &[T::Stop, T::TakeProfit],
    )?;
    refuse(
        trigger_signal.is_some(),
        "--trigger-signal",
        &[T::Stop, T::TakeProfit, T::TrailingStop],
    )?;
    refuse(
        max_deviation.is_some() || unit.is_some(),
        "--trailing-stop-max-deviation / --trailing-stop-deviation-unit",
        &[T::TrailingStop],
    )?;
    let required = |flag: &str, amount: Option<kraken_types::Amount>| {
        amount.map(Into::into).ok_or_else(|| {
            KrakenError::Validation(format!("{flag} is required for {order_type} orders"))
        })
    };
    let limit = || required("--price", price);
    let trigger = trigger_signal.map(signal);
    let kind = match order_type {
        T::Market => FuturesOrderKind::Market,
        T::Limit => FuturesOrderKind::Limit { price: limit()? },
        T::Post => FuturesOrderKind::PostOnly { price: limit()? },
        T::Ioc => FuturesOrderKind::ImmediateOrCancel { price: limit()? },
        T::Fok => FuturesOrderKind::FillOrKill { price: limit()? },
        T::Stop => FuturesOrderKind::Stop {
            stop_price: required("--stop-price", stop_price)?,
            limit_price: price.map(Into::into),
            trigger,
        },
        T::TakeProfit => FuturesOrderKind::TakeProfit {
            stop_price: required("--stop-price", stop_price)?,
            limit_price: price.map(Into::into),
            trigger,
        },
        T::TrailingStop => {
            let amount = required("--trailing-stop-max-deviation", max_deviation)?;
            let unit = unit.ok_or_else(|| {
                KrakenError::Validation(format!(
                    "--trailing-stop-deviation-unit is required for {order_type} orders"
                ))
            })?;
            let deviation = TrailingDeviation::new(amount, unit.into())?;
            FuturesOrderKind::TrailingStop {
                max_deviation: deviation.amount(),
                unit: deviation_unit(unit),
                trigger,
            }
        }
    };
    Ok(rest::SendOrder {
        symbol,
        side,
        size: size.into(),
        kind,
        cli_ord_id: client_order_id,
        reduce_only,
    })
}

fn edit_order(args: args::EditOrder) -> rest::EditOrder {
    let args::EditOrder {
        order_id,
        size,
        price,
        stop_price,
    } = args;
    rest::EditOrder {
        order: rest::FuturesOrderRef::OrderId(order_id),
        size: size.map(Into::into),
        limit_price: price.map(Into::into),
        stop_price: stop_price.map(Into::into),
    }
}

fn signal(signal: TriggerSignal) -> rest::TriggerSignal {
    match signal {
        TriggerSignal::Mark => rest::TriggerSignal::Mark,
        TriggerSignal::Index => rest::TriggerSignal::Index,
        TriggerSignal::Last => rest::TriggerSignal::Last,
    }
}

fn deviation_unit(unit: TrailingUnit) -> rest::DeviationUnit {
    match unit {
        TrailingUnit::Percent => rest::DeviationUnit::Percent,
        TrailingUnit::QuoteCurrency => rest::DeviationUnit::QuoteCurrency,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_contract::value_types::{TrailingUnit, TriggerSignal};
    use rust_decimal_macros::dec;

    fn order(order_type: FuturesOrderType) -> OrderRequest {
        OrderRequest {
            symbol: "PI_XBTUSD".into(),
            size: "1".parse().unwrap(),
            r#type: order_type,
            price: None,
            stop_price: None,
            trigger_signal: None,
            client_order_id: None,
            reduce_only: false,
            trailing_stop_max_deviation: None,
            trailing_stop_deviation_unit: None,
        }
    }

    fn refusal(order: OrderRequest) -> String {
        send_order(order, OrderSide::Buy).unwrap_err().to_string()
    }

    #[test]
    fn a_stop_carries_its_trigger_and_optional_limit() {
        let sent = send_order(
            OrderRequest {
                stop_price: Some("3000".parse().unwrap()),
                trigger_signal: Some(TriggerSignal::Mark),
                client_order_id: Some("my-order-123".into()),
                reduce_only: true,
                ..order(FuturesOrderType::Stop)
            },
            OrderSide::Sell,
        )
        .unwrap();
        assert_eq!(
            sent.kind,
            FuturesOrderKind::Stop {
                stop_price: dec!(3000),
                limit_price: None,
                trigger: Some(rest::TriggerSignal::Mark),
            }
        );
        assert_eq!(sent.cli_ord_id.as_deref(), Some("my-order-123"));
        assert!(sent.reduce_only);
    }

    #[test]
    fn a_trailing_stop_needs_both_deviation_flags() {
        let sent = send_order(
            OrderRequest {
                trailing_stop_max_deviation: Some("5".parse().unwrap()),
                trailing_stop_deviation_unit: Some(TrailingUnit::Percent),
                ..order(FuturesOrderType::TrailingStop)
            },
            OrderSide::Buy,
        )
        .unwrap();
        assert!(matches!(sent.kind, FuturesOrderKind::TrailingStop { .. }));
        let err = refusal(OrderRequest {
            trailing_stop_max_deviation: Some("5".parse().unwrap()),
            ..order(FuturesOrderType::TrailingStop)
        });
        assert!(
            err.contains("--trailing-stop-deviation-unit is required"),
            "{err}"
        );
    }

    fn trailing(max_deviation: &str, unit: TrailingUnit) -> OrderRequest {
        OrderRequest {
            trailing_stop_max_deviation: Some(max_deviation.parse().unwrap()),
            trailing_stop_deviation_unit: Some(unit),
            ..order(FuturesOrderType::TrailingStop)
        }
    }

    #[test]
    fn a_percent_trailing_stop_outside_live_kraken_range_never_reaches_the_venue() {
        for accepted in ["0.1", "50"] {
            assert!(send_order(trailing(accepted, TrailingUnit::Percent), OrderSide::Sell).is_ok());
        }
        for refused in ["0.09", "50.01"] {
            let err = refusal(trailing(refused, TrailingUnit::Percent));
            assert!(err.contains("from 0.1 to 50"), "{refused}: {err}");
        }
    }

    #[test]
    fn a_quote_currency_trailing_stop_has_no_range() {
        assert!(
            send_order(
                trailing("80000", TrailingUnit::QuoteCurrency),
                OrderSide::Sell
            )
            .is_ok()
        );
    }

    fn batch(rows: &str) -> Vec<rest::BatchInstruction> {
        serde_json::from_str(&format!("[{rows}]")).unwrap()
    }

    #[test]
    fn a_batch_with_an_out_of_range_percent_send_or_edit_is_refused_whole() {
        let send = r#"{"order":"send","order_tag":"1","orderType":"trailing_stop",
            "symbol":"PF_XBTUSD","side":"sell","size":1,
            "trailingStopMaxDeviation":60,"trailingStopDeviationUnit":"PERCENT"}"#;
        let edit = r#"{"order":"edit","order_id":"abc",
            "trailingStopMaxDeviation":0.05,"trailingStopDeviationUnit":"PERCENT"}"#;
        for row in [send, edit] {
            let err = check_batch_deviations(&batch(row)).unwrap_err().to_string();
            assert!(err.contains("from 0.1 to 50"), "{err}");
        }
    }

    #[test]
    fn a_batch_leaves_quote_and_unitless_deviations_to_the_venue() {
        let rows = r#"{"order":"edit","order_id":"a",
                "trailingStopMaxDeviation":80000,"trailingStopDeviationUnit":"QUOTE_CURRENCY"},
            {"order":"edit","order_id":"b","trailingStopMaxDeviation":60},
            {"order":"cancel","order_id":"c"}"#;
        assert!(check_batch_deviations(&batch(rows)).is_ok());
    }

    #[test]
    fn a_limit_without_a_price_is_refused() {
        let err = refusal(order(FuturesOrderType::Limit));
        assert!(
            err.contains("--price is required for limit orders"),
            "{err}"
        );
    }

    #[test]
    fn a_price_the_type_does_not_take_is_refused() {
        let err = refusal(OrderRequest {
            price: Some("50000".parse().unwrap()),
            ..order(FuturesOrderType::Market)
        });
        assert!(err.contains("--price is only valid for"), "{err}");
        let err = refusal(OrderRequest {
            stop_price: Some("49000".parse().unwrap()),
            trailing_stop_max_deviation: Some("5".parse().unwrap()),
            ..order(FuturesOrderType::Stop)
        });
        assert!(err.contains("only valid for trailing-stop orders"), "{err}");
    }
}
