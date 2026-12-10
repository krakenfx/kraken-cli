//! The ids one CLI cancel names.

use super::TradeError;
use crate::TxId;
use std::{collections::HashSet, hash::Hash};

/// Each argument split at `,` and trimmed, empty parts dropped.
pub(super) fn split_ids(args: &[impl AsRef<str>]) -> impl Iterator<Item = &str> {
    args.iter()
        .flat_map(|arg| arg.as_ref().split(','))
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// In first-seen order, so the request reads as the caller wrote it.
pub(super) fn distinct<T: Clone + Eq + Hash>(
    items: impl IntoIterator<Item = T>,
) -> impl Iterator<Item = T> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(move |item| seen.insert(item.clone()))
}

/// Not in the SDK: the txids one cancel names, each argument split at `,`,
/// trimmed, de-duplicated in order. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxIds(Vec<TxId>);

impl TxIds {
    #[must_use]
    pub fn as_slice(&self) -> &[TxId] {
        &self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, TxId> {
        self.0.iter()
    }
}

impl TryFrom<Vec<String>> for TxIds {
    type Error = TradeError;

    fn try_from(args: Vec<String>) -> Result<Self, Self::Error> {
        let ids: Vec<TxId> = distinct(split_ids(&args)).map(TxId::new).collect();
        if ids.is_empty() {
            return Err(TradeError::EmptyCancelRequest);
        }
        Ok(Self(ids))
    }
}

impl<'a> IntoIterator for &'a TxIds {
    type Item = &'a TxId;
    type IntoIter = std::slice::Iter<'a, TxId>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(args: &[&str]) -> Result<Vec<String>, TradeError> {
        TxIds::try_from(args.iter().map(ToString::to_string).collect::<Vec<_>>())
            .map(|ids| ids.iter().map(ToString::to_string).collect())
    }

    /// Regression: `OAAA,OBBB` was one id the venue had never heard of.
    #[test]
    fn a_comma_list_is_one_id_per_order() {
        assert_eq!(
            ids(&["OAAA-1,OBBB-2"]),
            Ok(vec!["OAAA-1".to_string(), "OBBB-2".to_string()])
        );
    }

    #[test]
    fn ids_are_trimmed_and_empty_parts_dropped() {
        assert_eq!(
            ids(&[" OAAA-1 , ,", "OBBB-2"]),
            Ok(vec!["OAAA-1".to_string(), "OBBB-2".to_string()])
        );
    }

    #[test]
    fn a_repeated_id_is_cancelled_once_in_first_seen_order() {
        assert_eq!(
            ids(&["OBBB-2,OAAA-1", "OBBB-2"]),
            Ok(vec!["OBBB-2".to_string(), "OAAA-1".to_string()])
        );
    }

    #[test]
    fn nothing_left_after_splitting_is_refused() {
        assert_eq!(ids(&[" , "]), Err(TradeError::EmptyCancelRequest));
        assert_eq!(ids(&[]), Err(TradeError::EmptyCancelRequest));
    }
}
