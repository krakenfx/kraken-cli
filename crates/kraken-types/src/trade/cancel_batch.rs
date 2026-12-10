//! Kraken's `CancelOrderBatch`: txids, userrefs and client order ids in one
//! request.

use super::{
    TradeError,
    cancel::{distinct, split_ids},
};
use crate::TxId;
use std::{fmt, ops::RangeInclusive, str::FromStr};

/// The published schema states no minimum, yet Kraken answers one id with
/// `EGeneral:Invalid arguments:batch size`.
const BATCH_CANCEL_IDS: RangeInclusive<usize> = 2..=50;

/// An order a cancel names by the txid Kraken gave it, or by the userref it
/// was placed with, which may match several orders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CancelTarget {
    TxId(TxId),
    UserRef(i32),
}

impl CancelTarget {
    /// The targets a CLI argument list names, split as [`super::TxIds`] splits
    /// its list.
    pub fn listed(args: &[impl AsRef<str>]) -> impl Iterator<Item = Result<Self, TradeError>> + '_ {
        split_ids(args).map(str::parse)
    }
}

/// Kraken's own reading: an id starting `O` (`SO` for a synthetic order) is a
/// txid, and any other must be an `i32` userref. Refusing the rest keeps a flag
/// that clap took as a value from being signed as an order id.
impl FromStr for CancelTarget {
    type Err = TradeError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.starts_with('O') || raw.starts_with("SO") {
            return Ok(Self::TxId(TxId::new(raw)));
        }
        raw.parse()
            .map(Self::UserRef)
            .map_err(|_| TradeError::invalid(format!("{raw:?} is neither a txid nor a userref")))
    }
}

impl fmt::Display for CancelTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TxId(txid) => txid.fmt(f),
            Self::UserRef(userref) => userref.fmt(f),
        }
    }
}

/// Not in the SDK, whose `CancelBatchRequest` takes client order ids alone and
/// sends one `CancelOrder` each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelOrderBatchRequest {
    targets: Vec<CancelTarget>,
    /// Opaque, not [`crate::ClOrdId`]: Kraken holds any 1 to 18 printable
    /// ASCII characters another client placed, and only it can say which exist.
    cl_ord_ids: Vec<String>,
}

impl CancelOrderBatchRequest {
    /// Repeats are dropped before the size check, as Kraken drops them; so are
    /// blank client ids, which no printable id can be.
    pub fn new(
        targets: impl IntoIterator<Item = CancelTarget>,
        cl_ord_ids: impl IntoIterator<Item = String>,
    ) -> Result<Self, TradeError> {
        let targets: Vec<_> = distinct(targets).collect();
        let cl_ord_ids: Vec<_> = distinct(
            cl_ord_ids
                .into_iter()
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty()),
        )
        .collect();
        let count = targets.len() + cl_ord_ids.len();
        if !BATCH_CANCEL_IDS.contains(&count) {
            return Err(TradeError::CancelBatchSizeOutOfRange {
                count,
                min: *BATCH_CANCEL_IDS.start(),
                max: *BATCH_CANCEL_IDS.end(),
            });
        }
        Ok(Self {
            targets,
            cl_ord_ids,
        })
    }

    #[must_use]
    pub fn into_parts(self) -> (Vec<CancelTarget>, Vec<String>) {
        (self.targets, self.cl_ord_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;

    #[test]
    fn a_numeric_listed_id_is_a_userref() {
        assert_eq!(
            CancelTarget::listed(&["OAAA-1,-42,SOBBB-2"]).collect::<Result<Vec<_>, _>>(),
            Ok(vec![
                CancelTarget::TxId(TxId::new("OAAA-1")),
                CancelTarget::UserRef(-42),
                CancelTarget::TxId(TxId::new("SOBBB-2")),
            ])
        );
    }

    #[test]
    fn an_id_kraken_cannot_read_is_refused() {
        for raw in ["--cl-ord-ids", "json", "2147483648"] {
            assert!(raw.parse::<CancelTarget>().is_err(), "{raw}");
        }
    }

    #[test]
    fn a_blank_client_id_counts_as_none() {
        let (_, cl_ord_ids) =
            CancelOrderBatchRequest::new([], [" grid.1 ".into(), "  ".into(), "b".into()])
                .unwrap()
                .into_parts();
        assert_eq!(cl_ord_ids, ["grid.1", "b"]);
    }

    #[test]
    fn targets_and_client_ids_share_one_bound() {
        let client = |n: usize| format!("client-{n}");
        assert!(CancelOrderBatchRequest::new([CancelTarget::UserRef(1)], [client(1)]).is_ok());
        let userrefs = (0..25).map(CancelTarget::UserRef);
        assert_eq!(
            CancelOrderBatchRequest::new(userrefs, (0..26).map(client)),
            Err(TradeError::CancelBatchSizeOutOfRange {
                count: 51,
                min: 2,
                max: 50
            })
        );
    }

    proptest! {
        #[test]
        fn a_built_batch_holds_two_to_fifty_distinct_ids(
            userrefs in proptest::collection::vec(-30i32..30, 0..80)
        ) {
            let distinct_count = userrefs.iter().collect::<HashSet<_>>().len();
            let built = CancelOrderBatchRequest::new(
                userrefs.into_iter().map(CancelTarget::UserRef),
                [],
            );
            prop_assert_eq!(built.is_ok(), (2..=50).contains(&distinct_count));
            if let Ok(batch) = built {
                prop_assert_eq!(batch.into_parts().0.len(), distinct_count);
            }
        }
    }
}
