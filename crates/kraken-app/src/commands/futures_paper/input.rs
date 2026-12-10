//! Contract input → typed futures paper requests. Malformed input is refused
//! here, before any network call or lock.

use crate::errors::{KrakenError, Result};
use kraken_contract::{
    futures::OrderRef,
    futures_paper as contract,
    json_input::JsonInput,
    value_types::{FuturesOrderType, TriggerSignal as ContractTriggerSignal},
};
use kraken_paper::{
    OrderSide, Rate,
    futures::{
        FuturesError,
        account::{AccountTerms, TermsUpdate},
        trade::{CancelRequest, DeviationUnit, OrderAmendRequest, OrderRequest, OrderType},
        types::{ClientOrderId, Leverage, OrderId, Perpetual},
    },
};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::Value;

pub(super) fn symbol(raw: &str) -> Result<Perpetual> {
    raw.parse().map_err(|e| FuturesError::Symbol(e).into())
}

pub(super) fn leverage(value: impl Into<Decimal>) -> Result<Leverage> {
    Leverage::try_from(value.into()).map_err(|e| FuturesError::Leverage(e).into())
}

fn fee_rate(value: impl Into<Decimal>) -> Result<Rate> {
    Rate::try_from(value.into()).map_err(|e| FuturesError::FeeRate(e).into())
}

pub(super) fn terms(init: contract::Init) -> Result<AccountTerms> {
    Ok(AccountTerms::new(
        init.balance.into(),
        init.currency,
        fee_rate(init.fee_rate)?,
    )?)
}

pub(super) fn terms_update(reset: contract::Reset) -> Result<TermsUpdate> {
    Ok(TermsUpdate {
        collateral: reset.balance.map(Into::into),
        currency: reset.currency,
        fee_rate: reset.fee_rate.map(fee_rate).transpose()?,
    })
}

pub(super) fn order_request(
    side: OrderSide,
    order: contract::OrderRequest,
) -> Result<OrderRequest> {
    Ok(OrderRequest {
        price: order.price.map(Into::into),
        stop_price: order.stop_price.map(Into::into),
        trigger_signal: order.trigger_signal.map(Into::into),
        client_order_id: order.client_order_id.map(ClientOrderId::from),
        reduce_only: order.reduce_only,
        leverage: order.leverage.map(leverage).transpose()?,
        trailing_stop_max_deviation: order.trailing_stop_max_deviation.map(Into::into),
        trailing_stop_deviation_unit: order.trailing_stop_deviation_unit.map(Into::into),
        ..OrderRequest::new(
            side,
            symbol(&order.symbol)?,
            engine_order_type(order.r#type),
            order.size.into(),
        )
    })
}

pub(super) fn amend_request(edit: contract::EditOrder) -> OrderAmendRequest {
    OrderAmendRequest {
        order_id: OrderId::from(edit.order_id),
        size: edit.size.map(Into::into),
        price: edit.price.map(Into::into),
        stop_price: edit.stop_price.map(Into::into),
    }
}

pub(super) fn cancel_request(cancel: contract::Cancel) -> Result<CancelRequest> {
    Ok(match OrderRef::try_from(cancel)? {
        OrderRef::OrderId(id) => CancelRequest::ById(OrderId::from(id)),
        OrderRef::ClientOrderId(id) => CancelRequest::ByClientId(ClientOrderId::from(id)),
    })
}

/// A batch: a JSON array of rows. Every row is read before anything is sent,
/// so one malformed row places nothing.
pub(super) fn batch(input: &JsonInput) -> Result<Vec<OrderRequest>> {
    let rows: Vec<Value> = input
        .decode()
        .map_err(|e| KrakenError::Validation(format!("Invalid batch order JSON: {e}")))?;
    if rows.is_empty() {
        return Err(KrakenError::Validation(
            "A futures paper batch needs at least one order".into(),
        ));
    }
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            batch_row(input, row).map_err(|e| e.labelled(&format!("Batch row {}", index + 1)))
        })
        .collect()
}

fn batch_row(input: &JsonInput, json: Value) -> Result<OrderRequest> {
    let row = serde_json::from_value::<BatchRow>(json)
        .map_err(|e| KrakenError::Validation(input.fault(e).to_string()))?;
    OrderRequest::try_from(row).map_err(|RowFault { field, error }| {
        if input.withholds_values() {
            KrakenError::Validation(format!(
                "'{field}' is invalid (values from a file are not echoed)"
            ))
        } else {
            error
        }
    })
}

/// One batch row, keyed like the `buy`/`sell` arguments. Any other key, such
/// as the live API's `reduceOnly`, is refused: dropping it would place a
/// different order.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchRow {
    symbol: String,
    side: String,
    size: Value,
    #[serde(rename = "type")]
    order_type: Option<FuturesOrderType>,
    price: Option<Value>,
    stop_price: Option<Value>,
    trigger_signal: Option<ContractTriggerSignal>,
    client_order_id: Option<String>,
    reduce_only: Option<bool>,
    leverage: Option<Value>,
    trailing_stop_max_deviation: Option<Value>,
    trailing_stop_deviation_unit: Option<DeviationUnit>,
}

/// A row refused at one field, kept apart so a file's value can be left out.
struct RowFault {
    field: &'static str,
    error: KrakenError,
}

impl TryFrom<BatchRow> for OrderRequest {
    type Error = RowFault;

    fn try_from(row: BatchRow) -> std::result::Result<Self, RowFault> {
        let at = |field| move |error| RowFault { field, error };
        let side = match row.side.as_str() {
            "buy" | "long" => OrderSide::Buy,
            "sell" | "short" => OrderSide::Sell,
            other => {
                return Err(at("side")(KrakenError::Validation(format!(
                    "Invalid side '{other}'. Use buy/long or sell/short."
                ))));
            }
        };
        let optional = |field: &'static str, value: Option<&Value>| {
            value
                .map(|value| batch_amount(field, value))
                .transpose()
                .map_err(at(field))
        };
        Ok(OrderRequest {
            price: optional("price", row.price.as_ref())?,
            stop_price: optional("stop_price", row.stop_price.as_ref())?,
            trigger_signal: row.trigger_signal.map(Into::into),
            client_order_id: row.client_order_id.map(ClientOrderId::from),
            reduce_only: row.reduce_only.unwrap_or(false),
            leverage: optional("leverage", row.leverage.as_ref())?
                .map(leverage)
                .transpose()
                .map_err(at("leverage"))?,
            trailing_stop_max_deviation: optional(
                "trailing_stop_max_deviation",
                row.trailing_stop_max_deviation.as_ref(),
            )?,
            trailing_stop_deviation_unit: row.trailing_stop_deviation_unit,
            ..OrderRequest::new(
                side,
                symbol(&row.symbol).map_err(at("symbol"))?,
                engine_order_type(row.order_type.unwrap_or(FuturesOrderType::Limit)),
                batch_amount("size", &row.size).map_err(at("size"))?,
            )
        })
    }
}

/// An amount in the CLI's strict grammar, so `"0_01"` is refused rather than
/// read as 1. A JSON number is read from its exact text, through `Decimal` so
/// an exponent form (`8e-6`) reaches the grammar as plain digits.
fn batch_amount(field: &str, value: &Value) -> Result<Decimal> {
    let parsed = match value {
        Value::String(text) => kraken_types::amount::parse(text).ok(),
        Value::Number(number) => kraken_types::amount::parse_number(number.as_str())
            .ok()
            .and_then(|exact| kraken_types::amount::parse(&exact.to_string()).ok()),
        _ => None,
    };
    parsed
        .ok_or_else(|| KrakenError::Validation(format!("'{field}' is not a valid number: {value}")))
}

// Exhaustive, so a new contract variant fails to compile here rather than
// reaching the engine unmapped. Contract and paper share a layer, so no `From`.
pub(super) fn engine_order_type(order_type: FuturesOrderType) -> OrderType {
    match order_type {
        FuturesOrderType::Market => OrderType::Market,
        FuturesOrderType::Limit => OrderType::Limit,
        FuturesOrderType::Post => OrderType::Post,
        FuturesOrderType::Stop => OrderType::Stop,
        FuturesOrderType::TakeProfit => OrderType::TakeProfit,
        FuturesOrderType::Ioc => OrderType::Ioc,
        FuturesOrderType::TrailingStop => OrderType::TrailingStop,
        FuturesOrderType::Fok => OrderType::Fok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn inline(json: &str) -> Result<Vec<OrderRequest>> {
        batch(&JsonInput::inline(json))
    }

    #[test]
    fn an_empty_batch_is_refused() {
        let err = inline("[]").unwrap_err();
        assert!(err.to_string().contains("at least one order"), "{err}");
    }

    #[test]
    fn a_batch_guarded_file_refusal_echoes_none_of_the_file() {
        for file in [
            r#"{"auths":{"registry":{"auth":"FAKE-SECRET"}}}"#,
            r#"[{"FAKE-SECRET":1}]"#,
            r#"["FAKE-SECRET"]"#,
            r#"[{"symbol":"PF_XBTUSD","side":"buy","size":"FAKE-SECRET"}]"#,
            r#"[{"symbol":"PF_XBTUSD","side":"FAKE-SECRET","size":1}]"#,
            r#"[{"symbol":"FAKE-SECRET","side":"buy","size":1}]"#,
        ] {
            let err = batch(&JsonInput::guarded_file(file))
                .unwrap_err()
                .to_string();
            assert!(!err.contains("FAKE-SECRET"), "{err}");
            assert!(!err.contains("auths"), "{err}");
        }
    }

    #[test]
    fn a_readable_file_row_refusal_keeps_the_reason_an_inline_one_gives() {
        let row = r#"[{"symbol":"PF_XBTUSD","side":"FAKE-SIDE","size":1}]"#;
        let from_file = batch(&JsonInput::file(row)).unwrap_err().to_string();
        let from_inline = inline(row).unwrap_err().to_string();
        assert_eq!(from_file, from_inline);
        assert!(from_file.contains("FAKE-SIDE"), "{from_file}");
    }

    #[test]
    fn every_contract_order_type_keeps_its_token_in_the_engine() {
        for &contract in <FuturesOrderType as clap::ValueEnum>::value_variants() {
            assert_eq!(
                engine_order_type(contract).to_string(),
                contract.to_string()
            );
        }
    }

    #[test]
    fn a_batch_row_takes_numbers_and_quoted_numbers_exactly() {
        let rows = inline(
            r#"[{"symbol":"pf_xbtusd","side":"long","size":0.000008,"price":"50000.10","leverage":10,"reduce_only":null}]"#,
        )
        .unwrap();
        let row = &rows[0];
        assert_eq!(row.symbol.as_str(), "PF_XBTUSD");
        assert_eq!(row.side, OrderSide::Buy);
        assert_eq!(
            row.order_type,
            OrderType::Limit,
            "a missing type is a limit"
        );
        assert_eq!(row.size, dec!(0.000008), "not refused as 8e-6");
        assert_eq!(row.price, Some(dec!(50000.10)));
        assert_eq!(row.leverage.map(Leverage::get), Some(dec!(10)));
        assert!(!row.reduce_only, "a null reduce_only reads as false");
    }

    /// A JSON number is read exactly, past the 17 digits an `f64` keeps.
    #[test]
    fn a_batch_number_keeps_the_digits_an_f64_would_round() {
        let rows =
            inline(r#"[{"symbol":"PF_XBTUSD","side":"buy","size":0.123456789012345678}]"#).unwrap();
        assert_eq!(rows[0].size, dec!(0.123456789012345678));
    }

    #[test]
    fn a_batch_exponent_number_reads_as_its_digits() {
        let rows = inline(r#"[{"symbol":"PF_XBTUSD","side":"buy","size":8e-6}]"#).unwrap();
        assert_eq!(rows[0].size, dec!(0.000008));
    }

    #[test]
    fn a_batch_number_that_needs_rounding_is_refused() {
        for raw in [
            "2.9e-28",
            "0.000000000000000000000000000001",
            "0.12345678901234567890123456789",
            "0.12345678901234567890123456789e0",
        ] {
            for field in ["size", "price", "stop_price", "trailing_stop_max_deviation"] {
                let mut row = serde_json::json!({
                    "symbol": "PF_XBTUSD", "side": "buy", "size": 1
                });
                row[field] = serde_json::from_str(raw).unwrap();
                let err = inline(&format!("[{row}]")).unwrap_err();
                assert!(
                    err.to_string()
                        .contains(&format!("'{field}' is not a valid number")),
                    "{raw}: {err}"
                );
            }
        }
    }

    #[test]
    fn a_digit_separator_is_refused_not_read_as_one() {
        let err = inline(r#"[{"symbol":"PF_XBTUSD","side":"buy","size":"0_01"}]"#).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Validation error: Batch row 1: 'size' is not a valid number: \"0_01\""
        );
    }

    #[test]
    fn a_live_api_key_is_refused_naming_its_row() {
        let err = inline(
            r#"[{"symbol":"PF_XBTUSD","side":"buy","size":1},
                {"symbol":"PF_XBTUSD","side":"sell","size":1,"reduceOnly":true}]"#,
        )
        .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("Batch row 2:"), "{message}");
        assert!(message.contains("unknown field `reduceOnly`"), "{message}");
    }

    #[test]
    fn a_batch_row_with_leverage_out_of_range_fails_the_whole_batch() {
        let err =
            inline(r#"[{"symbol":"PF_XBTUSD","side":"buy","size":1,"leverage":500}]"#).unwrap_err();
        assert!(
            err.to_string()
                .contains("leverage must be between 1 and 200"),
            "{err}"
        );
    }

    #[test]
    fn a_cancel_names_exactly_one_order() {
        let both = contract::Cancel {
            order_id: Some("FP-00001".into()),
            cli_ord_id: Some("mine".into()),
        };
        assert!(cancel_request(both).is_err());
        let neither = contract::Cancel {
            order_id: None,
            cli_ord_id: None,
        };
        assert!(cancel_request(neither).is_err());
    }
}
