//! Keep one receipt within the Starter Spot REST call counter.

use super::{Account, FillWindow};
use crate::errors::{KrakenError, Result};
use kraken_contract::account::PaidSelection;
use kraken_rest::spot::{Endpoint, Private, account as rest};
use std::fmt;

/// [Spot REST rate limits](https://docs.kraken.com/exchange/guides/rest/ratelimits).
const STARTER_POINTS: u8 = 15;

pub(super) trait ReceiptQuery: Endpoint<Access = Private> {
    const POINTS: u8;
}

impl ReceiptQuery for rest::QueryOrdersQuery {
    const POINTS: u8 = 1;
}

impl ReceiptQuery for rest::QueryTradesQuery {
    const POINTS: u8 = 1;
}

impl ReceiptQuery for rest::TradesHistoryQuery {
    const POINTS: u8 = 2;
}

impl ReceiptQuery for rest::LedgerQuery {
    const POINTS: u8 = 2;
}

pub(super) struct ReceiptReader<'a> {
    account: &'a Account,
    remaining: u8,
    scope: ReceiptScope,
}

pub(super) enum ReceiptScope {
    TimeRange,
    Orders {
        multiple: bool,
        span: Option<(i64, i64)>,
    },
}

impl From<&PaidSelection> for ReceiptScope {
    fn from(selection: &PaidSelection) -> Self {
        match selection {
            PaidSelection::Orders(ids) => Self::Orders {
                multiple: ids.len() > 1,
                span: None,
            },
            PaidSelection::Window { .. } => Self::TimeRange,
        }
    }
}

impl<'a> ReceiptReader<'a> {
    pub(super) fn new(account: &'a Account, scope: ReceiptScope) -> Self {
        Self {
            account,
            remaining: STARTER_POINTS,
            scope,
        }
    }

    pub(super) fn set_filled_order_count(&mut self, count: usize) {
        if let ReceiptScope::Orders { multiple, .. } = &mut self.scope {
            *multiple = count > 1;
        }
    }

    pub(super) fn check_order_windows(&mut self, windows: &[FillWindow]) -> Result<()> {
        if let ReceiptScope::Orders { span, .. } = &mut self.scope {
            *span = windows
                .first()
                .zip(windows.last())
                .map(|(first, last)| (first.start, last.end));
        }
        let per_window = rest::TradesHistoryQuery::POINTS + rest::LedgerQuery::POINTS;
        let available = self.remaining / per_window;
        if windows.len() > usize::from(available) {
            return Err(self.budget_error(format_args!(
                "fee receipt needs {} separate fill windows, but the remaining request budget \
                 covers at most {available}",
                windows.len()
            )));
        }
        Ok(())
    }

    pub(super) fn check_history_pages(&self, trade_pages: u64, ledger_pages: u64) -> Result<()> {
        let points = trade_pages
            .saturating_mul(rest::TradesHistoryQuery::POINTS.into())
            .saturating_add(ledger_pages.saturating_mul(rest::LedgerQuery::POINTS.into()));
        if points > u64::from(self.remaining) {
            return Err(self.budget_error(format_args!(
                "fee receipt needs at least {trade_pages} more trade history pages and \
                 {ledger_pages} ledger pages, exceeding the remaining {} request points",
                self.remaining
            )));
        }
        Ok(())
    }

    pub(super) async fn read<Q: ReceiptQuery>(&mut self, query: &Q) -> Result<Q::Response> {
        self.remaining = self.remaining.checked_sub(Q::POINTS).ok_or_else(|| {
            self.budget_error(format_args!("fee receipt exceeds the request budget"))
        })?;
        self.account.0.sign(query).await
    }

    fn budget_error(&self, reason: fmt::Arguments<'_>) -> KrakenError {
        let mut message = format!(
            "{reason}. Reads already made count against the key, so wait for its rate counter to \
             decay. "
        );
        match self.scope {
            ReceiptScope::TimeRange => {
                message.push_str("Request a narrower --start/--end time range.")
            }
            ReceiptScope::Orders { multiple, span } => {
                if multiple {
                    message.push_str("Split the order IDs across receipts. ");
                }
                message.push_str(
                    "Each order-ID receipt fits at most three separate fill windows. For a single \
                     order, use shorter --start/--end time ranges.",
                );
                if let Some((start, end)) = span {
                    message.push_str(&format!(" Indexed fills span --start {start} --end {end}."));
                }
            }
        }
        KrakenError::Validation(message)
    }
}
