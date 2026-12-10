//! The SDK's `/0/private/AddOrderBatch` request.

use super::{
    close::ConditionalClose,
    enums::{self, OFlag, OrderType, Side, StpType, TimeInForce, TriggerKind},
    error::TradeError,
    price::Price,
    rules,
};
use crate::{ClOrdId, amount};
use rust_decimal::Decimal;
use serde::{
    Deserialize, Deserializer,
    de::{self, Unexpected, Visitor},
};
use std::fmt;

/// Kraken places 2 to 15 orders per batch.
const MIN_BATCH_ORDERS: u32 = 2;
const MAX_BATCH_ORDERS: u32 = 15;

/// One entry in an order batch, with no pair: the batch has one. Deserializes
/// from Kraken's own field names (not in the SDK), the shape of a batch file;
/// an unknown field, a per-order `pair` included, is refused.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchOrderEntry {
    pub ordertype: OrderType,
    #[serde(rename = "type")]
    pub side: Side,
    #[serde(deserialize_with = "amount::deserialize")]
    pub volume: Decimal,
    #[serde(default)]
    pub price: Option<Price>,
    #[serde(default)]
    pub price2: Option<Price>,
    #[serde(default, deserialize_with = "deserialize_leverage")]
    pub leverage: Option<u8>,
    #[serde(default)]
    pub reduce_only: Option<bool>,
    #[serde(default, rename = "stptype")]
    pub stp_type: Option<StpType>,
    #[serde(default)]
    pub trigger: Option<TriggerKind>,
    #[serde(
        default,
        rename = "displayvol",
        deserialize_with = "amount::deserialize_option"
    )]
    pub display_vol: Option<Decimal>,
    /// Kraken's `starttm` as written; see
    /// [`crate::trade::OrderRequest::start_time`].
    #[serde(default, rename = "starttm")]
    pub start_time: Option<String>,
    #[serde(default, rename = "expiretm")]
    pub expire_time: Option<String>,
    #[serde(default)]
    pub cl_ord_id: Option<ClOrdId>,
    #[serde(default)]
    pub userref: Option<i32>,
    #[serde(default, deserialize_with = "enums::deserialize_oflags")]
    pub oflags: Option<Vec<OFlag>>,
    #[serde(
        default,
        rename = "timeinforce",
        deserialize_with = "enums::deserialize_time_in_force"
    )]
    pub time_in_force: Option<TimeInForce>,
    #[serde(default, rename = "close")]
    pub conditional_close: Option<ConditionalClose>,
}

impl BatchOrderEntry {
    /// Construct with the 3 required fields; every optional empty.
    pub fn new(ordertype: OrderType, side: Side, volume: Decimal) -> Self {
        Self {
            ordertype,
            side,
            volume,
            price: None,
            price2: None,
            leverage: None,
            reduce_only: None,
            stp_type: None,
            trigger: None,
            display_vol: None,
            start_time: None,
            expire_time: None,
            cl_ord_id: None,
            userref: None,
            oflags: None,
            time_in_force: None,
            conditional_close: None,
        }
    }

    #[must_use]
    pub fn price(mut self, price: impl Into<Price>) -> Self {
        self.price = Some(price.into());
        self
    }

    #[must_use]
    pub fn price2(mut self, price2: impl Into<Price>) -> Self {
        self.price2 = Some(price2.into());
        self
    }

    #[must_use]
    pub fn display_vol(mut self, display_vol: Decimal) -> Self {
        self.display_vol = Some(display_vol);
        self
    }

    /// The single order's rules, conflicting identifiers included.
    fn validate(&self) -> Result<(), TradeError> {
        rules::validate_add_order(&rules::OrderShape {
            order_type: self.ordertype,
            volume: self.volume,
            price: self.price.as_ref(),
            price2: self.price2.as_ref(),
            leverage: self.leverage,
            reduce_only: self.reduce_only,
            time_in_force: self.time_in_force,
            trigger: self.trigger,
            display_vol: self.display_vol,
            has_userref: self.userref.is_some(),
            has_cl_ord_id: self.cl_ord_id.is_some(),
            conditional_close: self.conditional_close.as_ref(),
        })
    }
}

/// Kraken's AddOrderBatch writes leverage as a string (`"2"`), and a JSON
/// integer means the same; `"2:1"` or `2.5` is refused, not guessed at.
fn deserialize_leverage<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    d.deserialize_any(LeverageVisitor)
}

struct LeverageVisitor;

impl<'de> Visitor<'de> for LeverageVisitor {
    type Value = Option<u8>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a whole-number leverage, as \"2\" or 2")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        u8::try_from(value)
            .map(Some)
            .map_err(|_| E::invalid_value(Unexpected::Unsigned(value), &self))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        // `u8::from_str` would also take "+2".
        let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
        digits
            .then(|| value.parse().ok())
            .flatten()
            .map(Some)
            .ok_or_else(|| E::invalid_value(Unexpected::Str(value), &self))
    }

    /// A number that is not an integer arrives as its exact text in a map.
    fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        let number =
            <Decimal as Deserialize>::deserialize(de::value::MapAccessDeserializer::new(map))?;
        Err(de::Error::invalid_value(
            Unexpected::Other(&number.to_string()),
            &self,
        ))
    }
}

/// `POST /0/private/AddOrderBatch` request: one top-level `pair`, 2–15 entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOrderBatchRequest {
    /// A string, not the SDK's `Symbol`: the CLI's pair grammar is its own
    /// change.
    pub pair: String,
    pub orders: Vec<BatchOrderEntry>,
    /// RFC 3339, sent as written; the SDK's `DeadlineSpec` cannot be sent yet.
    pub deadline: Option<String>,
    pub validate: bool,
}

impl AddOrderBatchRequest {
    /// Construct from the one shared pair and its entries; `validate` off.
    pub fn new(pair: impl Into<String>, orders: Vec<BatchOrderEntry>) -> Self {
        Self {
            pair: pair.into(),
            orders,
            deadline: None,
            validate: false,
        }
    }

    /// Dry run — the exchange validates every entry and places nothing.
    #[must_use]
    pub fn validate_only(mut self, validate: bool) -> Self {
        self.validate = validate;
        self
    }

    #[must_use]
    pub fn deadline(mut self, deadline: impl Into<String>) -> Self {
        self.deadline = Some(deadline.into());
        self
    }

    /// The 2–15 size bound plus the per-entry rules.
    pub fn validate(&self) -> Result<(), TradeError> {
        let in_range = u32::try_from(self.orders.len())
            .is_ok_and(|n| (MIN_BATCH_ORDERS..=MAX_BATCH_ORDERS).contains(&n));
        if !in_range {
            return Err(TradeError::BatchSizeOutOfRange {
                min: MIN_BATCH_ORDERS,
                max: MAX_BATCH_ORDERS,
            });
        }
        self.orders.iter().try_for_each(BatchOrderEntry::validate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trade::CloseOrderType;

    const LIMIT_BUY: &str = r#"{"ordertype":"limit","type":"buy","volume":"0.01","price":"50000"}"#;

    fn dec(raw: &str) -> Decimal {
        raw.parse().unwrap()
    }

    fn batch_of(count: usize) -> AddOrderBatchRequest {
        let entry = serde_json::from_str::<BatchOrderEntry>(LIMIT_BUY).unwrap();
        AddOrderBatchRequest::new("XBTUSD", vec![entry; count])
    }

    #[test]
    fn a_batch_holds_two_to_fifteen_orders() {
        for count in [0, 1, 16] {
            assert_eq!(
                batch_of(count).validate(),
                Err(TradeError::BatchSizeOutOfRange { min: 2, max: 15 }),
                "{count}"
            );
        }
        for count in [2, 15] {
            batch_of(count).validate().unwrap();
        }
    }

    #[test]
    fn every_entry_is_held_to_the_order_rules() {
        let mut batch = batch_of(2);
        batch.orders[1].ordertype = OrderType::Market;
        let refused = batch.validate().unwrap_err().to_string();
        assert!(
            refused.contains("a market order takes no price"),
            "{refused}"
        );
    }

    /// Regression: the ETHUSD sell went out on the XBTUSD batch.
    #[test]
    fn an_entry_naming_a_pair_is_refused() {
        let err = serde_json::from_str::<BatchOrderEntry>(
            r#"{"pair":"ETHUSD","ordertype":"limit","type":"sell","volume":"1","price":"5000"}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown field `pair`"), "{err}");
    }

    #[test]
    fn a_misspelt_field_is_refused() {
        let err = serde_json::from_str::<BatchOrderEntry>(
            r#"{"ordertype":"limit","type":"buy","volume":"1","pirce":"5"}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown field `pirce`"), "{err}");
    }

    /// Regression: `0_01` went out as volume 1.
    #[test]
    fn a_volume_outside_the_amount_grammar_is_refused() {
        for volume in [r#""0_01""#, "0.01"] {
            let entry = format!(r#"{{"ordertype":"market","type":"buy","volume":{volume}}}"#);
            assert!(
                serde_json::from_str::<BatchOrderEntry>(&entry).is_err(),
                "{volume}"
            );
        }
    }

    /// Regression: an entry could carry both, which a single order refuses.
    #[test]
    fn an_entry_with_both_identifiers_is_refused() {
        let mut batch = batch_of(2);
        batch.orders[0].userref = Some(7);
        batch.orders[0].cl_ord_id = Some(ClOrdId::new("grid-1").unwrap());
        assert_eq!(
            batch.validate(),
            Err(TradeError::ConflictingOrderIdentifiers)
        );
    }

    /// Kraken's AddOrder takes volume 0 to close a margin position.
    #[test]
    fn a_zero_volume_entry_needs_leverage() {
        let mut batch = batch_of(2);
        batch.orders[0].volume = Decimal::ZERO;
        let refused = batch.validate().unwrap_err().to_string();
        assert!(refused.contains("must be greater than 0"), "{refused}");
        batch.orders[0].leverage = Some(2);
        batch.validate().unwrap();
    }

    /// Regression: `"leverage":"2"`, Kraken's own form, stopped decoding.
    #[test]
    fn leverage_reads_as_a_digit_string_or_an_integer() {
        for leverage in [r#""2""#, "2"] {
            let entry: BatchOrderEntry = serde_json::from_str(&format!(
                r#"{{"ordertype":"limit","type":"buy","volume":"1","price":"5","leverage":{leverage}}}"#
            ))
            .unwrap();
            assert_eq!(entry.leverage, Some(2), "{leverage}");
        }
    }

    #[test]
    fn leverage_that_is_not_a_whole_number_is_refused() {
        for leverage in [r#""2:1""#, r#""+2""#, r#""""#, "2.5", "-2", "256"] {
            let entry = format!(
                r#"{{"ordertype":"limit","type":"buy","volume":"1","price":"5","leverage":{leverage}}}"#
            );
            assert!(
                serde_json::from_str::<BatchOrderEntry>(&entry).is_err(),
                "{leverage}"
            );
        }
    }

    #[test]
    fn a_fractional_leverage_is_refused_by_its_value() {
        let entry = r#"{"ordertype":"limit","type":"buy","volume":"1","price":"5","leverage":2.5}"#;
        let err = serde_json::from_str::<BatchOrderEntry>(entry).unwrap_err();
        assert!(err.to_string().contains("invalid value: 2.5"), "{err}");
    }

    /// A batch file in Kraken's REST spelling decodes to the SDK's shape.
    #[test]
    fn a_full_entry_decodes_from_krakens_field_names() {
        let entry: BatchOrderEntry = serde_json::from_str(
            r#"{"ordertype":"stop-loss-limit","type":"sell","volume":"0.5","price":"48000",
                "price2":"47900","leverage":2,"reduce_only":true,"stptype":"cancel-both",
                "trigger":"index","starttm":"+60","expiretm":"0","cl_ord_id":"grid-1",
                "oflags":"post,fciq","timeinforce":"GTC",
                "close":{"ordertype":"limit","price":"52000"}}"#,
        )
        .unwrap();
        let mut expected = BatchOrderEntry::new(OrderType::StopLossLimit, Side::Sell, dec("0.5"))
            .price(dec("48000"))
            .price2(dec("47900"));
        expected.leverage = Some(2);
        expected.reduce_only = Some(true);
        expected.stp_type = Some(StpType::CancelBoth);
        expected.trigger = Some(TriggerKind::Index);
        expected.start_time = Some("+60".into());
        expected.expire_time = Some("0".into());
        expected.cl_ord_id = Some(ClOrdId::new("grid-1").unwrap());
        expected.oflags = Some(vec![OFlag::Post, OFlag::Fciq]);
        expected.time_in_force = Some(TimeInForce::Gtc);
        expected.conditional_close =
            Some(ConditionalClose::new(CloseOrderType::Limit, dec("52000")));
        assert_eq!(entry, expected);
    }
}
