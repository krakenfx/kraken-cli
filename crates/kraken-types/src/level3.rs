//! An L3 book for consumers that require lossless JSON numbers as strings.

use crate::{Pair, TxId};
use rust_decimal::Decimal;
use serde::Serialize;

/// Individual orders at both sides of one Spot market.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Book {
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub pair: Pair,
    pub bids: Vec<Order>,
    pub asks: Vec<Order>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Order {
    #[serde(serialize_with = "rust_decimal::serde::str::serialize")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub price: Decimal,
    #[serde(serialize_with = "rust_decimal::serde::str::serialize")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub qty: Decimal,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub order_id: TxId,
    /// Unix nanoseconds as decimal digits, including values above 2^53.
    #[serde(serialize_with = "decimal_digits")]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "String", regex(pattern = r"^[0-9]+$"))
    )]
    pub timestamp: u64,
}

fn decimal_digits<S: serde::Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}
