//! The SDK's `/0/private/AddOrder` request, with the fields the CLI sends.

use super::{
    close::ConditionalClose,
    enums::{OFlag, OrderType, Side, StpType, TimeInForce, TriggerKind},
    error::TradeError,
    price::Price,
    rules,
};
use crate::ClOrdId;
use rust_decimal::Decimal;

/// `/0/private/AddOrder` request. The SDK's `margin` is left out: the CLI
/// sends REST, where it has no form.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderRequest {
    pub side: Side,
    /// A string, not the SDK's `Symbol`: the CLI's pair grammar is its own
    /// change.
    pub pair: String,
    pub volume: Decimal,
    pub order_type: OrderType,
    pub price: Option<Price>,
    pub price2: Option<Price>,
    pub leverage: Option<u8>,
    pub oflags: Vec<OFlag>,
    pub reduce_only: Option<bool>,
    pub stp_type: Option<StpType>,
    pub trigger: Option<TriggerKind>,
    pub time_in_force: Option<TimeInForce>,
    pub display_vol: Option<Decimal>,
    /// Kraken's `starttm` as written (`0`, `+<seconds>` or a Unix time): the
    /// SDK's `TimeSpec` holds only the last.
    pub start_time: Option<String>,
    /// Kraken's `expiretm`, in `start_time`'s forms.
    pub expire_time: Option<String>,
    /// RFC 3339, sent as written; the SDK's `DeadlineSpec` cannot be sent yet.
    pub deadline: Option<String>,
    pub userref: Option<i32>,
    pub cl_ord_id: Option<ClOrdId>,
    pub conditional_close: Option<ConditionalClose>,
    pub validate: bool,
}

impl OrderRequest {
    /// A market order, as in the SDK; [`Self::order_type`] picks another.
    pub fn new(pair: impl Into<String>, volume: Decimal, side: Side) -> Self {
        Self {
            side,
            pair: pair.into(),
            volume,
            order_type: OrderType::Market,
            price: None,
            price2: None,
            leverage: None,
            oflags: Vec::new(),
            reduce_only: None,
            stp_type: None,
            trigger: None,
            time_in_force: None,
            display_vol: None,
            start_time: None,
            expire_time: None,
            deadline: None,
            userref: None,
            cl_ord_id: None,
            conditional_close: None,
            validate: false,
        }
    }

    #[must_use]
    pub fn order_type(mut self, order_type: OrderType) -> Self {
        self.order_type = order_type;
        self
    }

    /// Primary price leg — absolute [`Price`] or relative offset; `Decimal`
    /// converts.
    #[must_use]
    pub fn price(mut self, price: impl Into<Price>) -> Self {
        self.price = Some(price.into());
        self
    }

    /// Secondary price leg (the limit leg of a triggered-limit order type).
    #[must_use]
    pub fn price2(mut self, price2: impl Into<Price>) -> Self {
        self.price2 = Some(price2.into());
        self
    }

    #[must_use]
    pub fn leverage(mut self, leverage: u8) -> Self {
        self.leverage = Some(leverage);
        self
    }

    /// Replace the order-flag set.
    #[must_use]
    pub fn oflags(mut self, oflags: Vec<OFlag>) -> Self {
        self.oflags = oflags;
        self
    }

    /// Reduce-only: close against an open margin position, never open one.
    #[must_use]
    pub fn reduce_only(mut self, reduce_only: bool) -> Self {
        self.reduce_only = Some(reduce_only);
        self
    }

    #[must_use]
    pub fn stp_type(mut self, stp_type: StpType) -> Self {
        self.stp_type = Some(stp_type);
        self
    }

    /// Price signal (`last`/`index`) that fires a triggered order type.
    #[must_use]
    pub fn trigger(mut self, trigger: TriggerKind) -> Self {
        self.trigger = Some(trigger);
        self
    }

    /// Time-in-force; FOK is limit-types-only (rejected by `validate()`
    /// otherwise).
    #[must_use]
    pub fn time_in_force(mut self, time_in_force: TimeInForce) -> Self {
        self.time_in_force = Some(time_in_force);
        self
    }

    /// Visible iceberg slice in base currency.
    #[must_use]
    pub fn display_vol(mut self, display_vol: Decimal) -> Self {
        self.display_vol = Some(display_vol);
        self
    }

    #[must_use]
    pub fn start_time(mut self, start_time: impl Into<String>) -> Self {
        self.start_time = Some(start_time.into());
        self
    }

    #[must_use]
    pub fn expire_time(mut self, expire_time: impl Into<String>) -> Self {
        self.expire_time = Some(expire_time.into());
        self
    }

    #[must_use]
    pub fn deadline(mut self, deadline: impl Into<String>) -> Self {
        self.deadline = Some(deadline.into());
        self
    }

    /// Numeric client tag; mutually exclusive with [`Self::cl_ord_id`].
    #[must_use]
    pub fn userref(mut self, userref: i32) -> Self {
        self.userref = Some(userref);
        self
    }

    /// Client order id; mutually exclusive with [`Self::userref`].
    #[must_use]
    pub fn cl_ord_id(mut self, cl_ord_id: ClOrdId) -> Self {
        self.cl_ord_id = Some(cl_ord_id);
        self
    }

    #[must_use]
    pub fn conditional_close(mut self, conditional_close: ConditionalClose) -> Self {
        self.conditional_close = Some(conditional_close);
        self
    }

    /// Dry run — the exchange validates the order and places nothing.
    #[must_use]
    pub fn validate_only(mut self, validate: bool) -> Self {
        self.validate = validate;
        self
    }

    /// The SDK's checks, then the CLI's stricter ones.
    pub fn validate(&self) -> Result<(), TradeError> {
        rules::validate_add_order(&rules::OrderShape {
            order_type: self.order_type,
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

/// Not in the SDK: an [`OrderRequest`] that passed [`OrderRequest::validate`],
/// so a path taking one cannot price, gate or send an unchecked order.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidOrder(OrderRequest);

impl ValidOrder {
    #[must_use]
    pub fn request(&self) -> &OrderRequest {
        &self.0
    }

    /// `None` where the order does not name the price it fills at: a trigger
    /// or a relative price.
    #[must_use]
    pub fn fill_price(&self) -> Option<FillPrice> {
        match (self.0.order_type, self.0.price) {
            (OrderType::Market, _) => Some(FillPrice::Touch),
            (OrderType::Limit, Some(Price::Absolute(limit))) => Some(FillPrice::Limit(limit)),
            _ => None,
        }
    }
}

/// Not in the SDK: the price a [`ValidOrder`] fills at, as the order names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillPrice {
    /// The best price on the other side of the book, as a market order fills.
    Touch,
    /// A limit order's own price.
    Limit(Decimal),
}

impl TryFrom<OrderRequest> for ValidOrder {
    type Error = TradeError;

    fn try_from(request: OrderRequest) -> Result<Self, Self::Error> {
        request.validate()?;
        Ok(Self(request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trade::{CloseOrderType, PriceUnit};

    fn dec(raw: &str) -> Decimal {
        raw.parse().unwrap()
    }

    fn limit() -> OrderRequest {
        OrderRequest::new("XBTUSD", dec("0.01"), Side::Buy)
            .order_type(OrderType::Limit)
            .price(dec("50000"))
    }

    fn offset(value: &str) -> Price {
        Price::Offset {
            unit: PriceUnit::Quote,
            value: dec(value),
        }
    }

    fn refusal(request: &OrderRequest) -> String {
        request.validate().unwrap_err().to_string()
    }

    #[test]
    fn a_limit_order_with_its_price_passes() {
        limit().validate().unwrap();
    }

    #[test]
    fn userref_and_cl_ord_id_together_are_refused() {
        let request = limit()
            .userref(1)
            .cl_ord_id(ClOrdId::new("my-order").unwrap());
        assert_eq!(
            request.validate(),
            Err(TradeError::ConflictingOrderIdentifiers)
        );
    }

    #[test]
    fn settle_position_needs_leverage() {
        let request = limit().order_type(OrderType::SettlePosition);
        assert_eq!(
            request.validate(),
            Err(TradeError::SettlePositionRequiresLeverage)
        );
        request.leverage(2).validate().unwrap();
    }

    #[test]
    fn reduce_only_needs_leverage_above_one() {
        for request in [
            limit().reduce_only(true),
            limit().reduce_only(true).leverage(1),
        ] {
            assert_eq!(
                request.validate(),
                Err(TradeError::ReduceOnlyRequiresLeverage)
            );
        }
        limit().reduce_only(true).leverage(2).validate().unwrap();
    }

    #[test]
    fn fill_or_kill_is_only_for_limit_priced_types() {
        let request =
            OrderRequest::new("XBTUSD", dec("1"), Side::Buy).time_in_force(TimeInForce::Fok);
        assert!(refusal(&request).contains("fill-or-kill"));
        limit().time_in_force(TimeInForce::Fok).validate().unwrap();
    }

    #[test]
    fn a_trailing_stop_takes_a_positive_offset_only() {
        let trailing = |price: Price| limit().order_type(OrderType::TrailingStop).price(price);
        for refused in [dec("100").into(), offset("-100")] {
            assert_eq!(
                trailing(refused).validate(),
                Err(TradeError::TrailingOffsetSign),
                "{refused:?}"
            );
        }
        trailing(offset("100")).validate().unwrap();
    }

    /// `price2` is the limit offset, which Kraken takes with + or -.
    #[test]
    fn a_trailing_stop_limit_takes_a_positive_offset_beside_a_signed_price2() {
        let trailing_limit = |price: Price| {
            limit()
                .order_type(OrderType::TrailingStopLimit)
                .price(price)
                .price2(offset("-10"))
        };
        trailing_limit(offset("100")).validate().unwrap();
        assert_eq!(
            trailing_limit(offset("-100")).validate(),
            Err(TradeError::TrailingOffsetSign)
        );
    }

    #[test]
    fn a_trailing_stop_limit_needs_a_relative_price2() {
        let request = limit()
            .order_type(OrderType::TrailingStopLimit)
            .price(offset("100"));
        assert!(refusal(&request).contains("requires a relative price2"));
        assert!(refusal(&request.clone().price2(dec("5"))).contains("price2 must be a relative"));
        request.price2(offset("5")).validate().unwrap();
    }

    #[test]
    fn a_trailing_close_leg_takes_a_positive_offset_only() {
        for refused in [dec("49000").into(), offset("-100")] {
            let request = limit()
                .conditional_close(ConditionalClose::new(CloseOrderType::TrailingStop, refused));
            assert_eq!(
                request.validate(),
                Err(TradeError::TrailingOffsetSign),
                "{refused:?}"
            );
        }
        limit()
            .conditional_close(ConditionalClose::new(
                CloseOrderType::TrailingStop,
                offset("100"),
            ))
            .validate()
            .unwrap();
    }

    #[test]
    fn only_a_market_order_or_an_absolute_limit_names_its_fill_price() {
        let fill = |request: OrderRequest| ValidOrder::try_from(request).unwrap().fill_price();
        assert_eq!(fill(limit()), Some(FillPrice::Limit(dec("50000"))));
        let market = OrderRequest::new("XBTUSD", dec("0.01"), Side::Buy);
        assert_eq!(fill(market), Some(FillPrice::Touch));
        for unknown in [
            limit().price(offset("-100")),
            limit().order_type(OrderType::StopLoss),
        ] {
            assert_eq!(fill(unknown.clone()), None, "{unknown:?}");
        }
    }

    /// Regression: a limit close sent a `close[price2]` Kraken ignores.
    #[test]
    fn a_one_price_close_leg_takes_no_price2() {
        let request = limit().conditional_close(
            ConditionalClose::new(CloseOrderType::Limit, dec("51000")).price2(dec("50900")),
        );
        assert!(refusal(&request).contains("`price2` is only valid on"));
    }

    /// Regression: Kraken refused it only after a live AddOrder.
    #[test]
    fn a_two_price_close_leg_needs_its_price2() {
        let request = limit().conditional_close(ConditionalClose::new(
            CloseOrderType::StopLossLimit,
            dec("49000"),
        ));
        assert!(refusal(&request).contains("stop-loss-limit orders require a `price2`"));
    }

    #[test]
    fn a_spot_order_needs_a_volume_above_zero() {
        let request = OrderRequest::new("XBTUSD", Decimal::ZERO, Side::Buy);
        assert!(refusal(&request).contains("`volume` must be greater than 0"));
    }

    /// Regression: the margin close Kraken documents was refused.
    #[test]
    fn a_leveraged_order_may_send_volume_zero_to_close_its_position() {
        OrderRequest::new("XBTUSD", Decimal::ZERO, Side::Sell)
            .leverage(2)
            .reduce_only(true)
            .validate()
            .unwrap();
    }

    /// Regression: the receipt showed a price Kraken never used.
    #[test]
    fn a_market_order_takes_no_price() {
        let request = limit().order_type(OrderType::Market);
        assert!(refusal(&request).contains("a market order takes no price"));
    }

    #[test]
    fn a_priced_type_needs_its_price() {
        for order_type in [
            OrderType::Limit,
            OrderType::Iceberg,
            OrderType::StopLoss,
            OrderType::TakeProfit,
        ] {
            let mut request = limit().order_type(order_type);
            request.price = None;
            request.display_vol = Some(dec("0.001"));
            let refused = request.validate().unwrap_err().to_string();
            assert!(
                refused.contains("require a `price`"),
                "{order_type}: {refused}"
            );
        }
    }

    #[test]
    fn price2_is_only_for_the_two_price_types() {
        assert!(refusal(&limit().price2(dec("60000"))).contains("`price2` is only valid on"));
        let stop_limit = limit().order_type(OrderType::StopLossLimit);
        assert!(refusal(&stop_limit).contains("stop-loss-limit orders require a `price2`"));
        stop_limit.price2(dec("49000")).validate().unwrap();
    }

    /// Regression: a limit order dropped it.
    #[test]
    fn displayvol_is_only_for_icebergs() {
        assert!(
            refusal(&limit().display_vol(dec("0.001")))
                .contains("a display volume is only valid on iceberg")
        );
    }

    #[test]
    fn an_iceberg_needs_its_displayvol() {
        let iceberg = limit().order_type(OrderType::Iceberg);
        assert!(refusal(&iceberg).contains("iceberg orders require a display volume"));
        iceberg.display_vol(dec("0.001")).validate().unwrap();
    }

    #[test]
    fn a_trigger_is_only_for_triggered_types() {
        assert!(refusal(&limit().trigger(TriggerKind::Last)).contains("a trigger is only valid"));
        limit()
            .order_type(OrderType::StopLoss)
            .trigger(TriggerKind::Index)
            .validate()
            .unwrap();
    }

    #[test]
    fn an_order_validation_refuses_never_becomes_a_valid_order() {
        let unpriced =
            OrderRequest::new("XBTUSD", dec("0.01"), Side::Buy).order_type(OrderType::Limit);
        assert_eq!(
            ValidOrder::try_from(unpriced.clone()).unwrap_err(),
            unpriced.validate().unwrap_err()
        );
    }
}
