//! The stable `code` a fixable failure publishes beside its [`ErrorCategory`],
//! with the facts an agent corrects the order with.

use crate::ErrorCategory;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;

/// A failure an agent can fix: its tag (`code`) and fields ride the envelope
/// flat beside `error` and `message`. The tag strings are published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Rejection {
    /// The volume is under the pair's `ordermin`, or the cost under its
    /// `costmin`.
    OrderBelowMinimum {
        /// The pair as the order named it.
        #[serde(skip_serializing_if = "Option::is_none")]
        pair: Option<String>,
        /// Absent when the pair's limits could not be read.
        #[serde(flatten)]
        limits: Option<PairLimits>,
    },
    /// The quote budget cannot buy the pair's minimum before submission.
    SpendBelowMinimum {
        pair: String,
        #[serde(flatten)]
        limits: PairLimits,
    },
    /// A trailing stop's offset lacks the `+` Kraken needs on both sides.
    TrailingOffsetSign,
    /// Kraken's margin pool has no funds now: the account is not the cause.
    MarginPoolUnavailable,
    /// The account may only reduce positions on the selected margin market.
    NonEcp,
    /// The account's own margin does not cover the order.
    InsufficientMargin {
        /// Absent when the amounts could not be read.
        #[serde(flatten)]
        shortfall: Option<MarginShortfall>,
    },
}

impl Rejection {
    #[must_use]
    pub const fn category(&self) -> ErrorCategory {
        match self {
            // Kraken refused the order by name, so nothing reached the book.
            Self::OrderBelowMinimum { .. }
            | Self::MarginPoolUnavailable
            | Self::NonEcp
            | Self::InsufficientMargin { .. } => ErrorCategory::Api,
            // Refused before the order is sent.
            Self::TrailingOffsetSign | Self::SpendBelowMinimum { .. } => ErrorCategory::Validation,
        }
    }

    /// What Kraken's own text leaves out, where readers take it the wrong way.
    #[must_use]
    pub const fn explanation(&self) -> Option<&'static str> {
        match self {
            Self::NonEcp => Some(
                "Opening margin positions on this market requires Eligible Contract Participant \
                 (ECP) status. Do not retry this order or switch pairs automatically. Eligible US \
                 retail clients can select Unlock on the order form of a Spot & Margin market in \
                 Kraken Pro and choose a listed retail pair ending in :BTNL once approved.",
            ),
            Self::MarginPoolUnavailable => Some(
                "Kraken's margin pool has no funds now. The account is not the cause; retry later.",
            ),
            Self::OrderBelowMinimum { .. }
            | Self::SpendBelowMinimum { .. }
            | Self::TrailingOffsetSign
            | Self::InsufficientMargin { .. } => None,
        }
    }
}

/// A pair's order limits, as Kraken's `AssetPairs` lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PairLimits {
    #[serde(with = "rust_decimal::serde::str")]
    pub ordermin: Decimal,
    /// Not every pair lists a cost minimum.
    #[serde(
        with = "rust_decimal::serde::str_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub costmin: Option<Decimal>,
    pub lot_decimals: u32,
}

/// The margin an order needs against the margin the account has free, in
/// the pair's quote asset, as paper futures names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarginShortfall {
    #[serde(with = "rust_decimal::serde::str")]
    pub required: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub available: Decimal,
    pub asset: String,
}

impl MarginShortfall {
    /// `required` rounds up to these decimals, so an order sized to it is never
    /// short.
    const REQUIRED_DECIMALS: u32 = 8;

    /// An order of `cost` at `leverage` needs `cost / leverage`; `None` for a
    /// leverage of zero.
    #[must_use]
    pub fn new(
        cost: Decimal,
        leverage: u8,
        available: Decimal,
        asset: impl Into<String>,
    ) -> Option<Self> {
        let required = cost.checked_div(Decimal::from(leverage))?;
        Some(Self {
            // A book price's scale would print as trailing zeros.
            required: required
                .round_dp_with_strategy(
                    Self::REQUIRED_DECIMALS,
                    RoundingStrategy::ToPositiveInfinity,
                )
                .normalize(),
            available,
            asset: asset.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dec(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    #[test]
    fn the_limits_ride_flat_beside_the_code_as_exact_strings() {
        let rejection = Rejection::OrderBelowMinimum {
            pair: Some("BTC/USD".into()),
            limits: Some(PairLimits {
                ordermin: dec("0.00006"),
                costmin: Some(dec("0.5")),
                lot_decimals: 8,
            }),
        };
        assert_eq!(
            serde_json::to_value(&rejection).unwrap(),
            json!({
                "code": "order_below_minimum",
                "pair": "BTC/USD",
                "ordermin": "0.00006",
                "costmin": "0.5",
                "lot_decimals": 8,
            })
        );
    }

    #[test]
    fn a_shortfall_needs_the_cost_over_the_leverage() {
        let shortfall = MarginShortfall::new(dec("3000000"), 2, dec("609966.7396"), "USD").unwrap();
        assert_eq!(
            serde_json::to_value(Rejection::InsufficientMargin {
                shortfall: Some(shortfall)
            })
            .unwrap(),
            json!({
                "code": "insufficient_margin",
                "required": "1500000",
                "available": "609966.7396",
                "asset": "USD",
            })
        );
    }

    #[test]
    fn a_zero_leverage_has_no_shortfall() {
        assert_eq!(MarginShortfall::new(dec("1"), 0, dec("1"), "USD"), None);
    }

    #[test]
    fn a_required_margin_that_does_not_end_rounds_up() {
        let shortfall = MarginShortfall::new(dec("1"), 3, dec("0"), "USD").unwrap();
        assert_eq!(shortfall.required, dec("0.33333334"));
    }
}
