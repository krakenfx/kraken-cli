//! Opt-in serializable views of Spot reads that retain every original wire
//! field.

use super::{account, market};
use crate::{Id, KeyedRows, Pair, UnixTime};
use kraken_types::time::IsoTimestamp;
use serde::Serialize;

/// A view of a read with UTC ISO 8601 fields beside its original timestamps.
/// A timestamp without a [`UnixTime::iso8601`] value has no ISO field.
pub trait IsoTimes {
    type View<'a>: Serialize
    where
        Self: 'a;

    fn with_iso_times(&self) -> Self::View<'_>;
}

#[derive(Debug, Serialize)]
pub struct TimedRow<'a, T> {
    #[serde(flatten)]
    pub row: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_iso: Option<IsoTimestamp>,
}

impl IsoTimes for market::Trade {
    type View<'a> = TimedRow<'a, Self>;

    fn with_iso_times(&self) -> Self::View<'_> {
        TimedRow {
            row: self,
            time_iso: self.time.iso8601(),
        }
    }
}

impl IsoTimes for market::Spread {
    type View<'a> = TimedRow<'a, Self>;

    fn with_iso_times(&self) -> Self::View<'_> {
        TimedRow {
            row: self,
            time_iso: UnixTime::from(self.time).iso8601(),
        }
    }
}

impl IsoTimes for account::Fill {
    type View<'a> = TimedRow<'a, Self>;

    fn with_iso_times(&self) -> Self::View<'_> {
        TimedRow {
            row: self,
            time_iso: self.time.iso8601(),
        }
    }
}

impl IsoTimes for account::LedgerEntry {
    type View<'a> = TimedRow<'a, Self>;

    fn with_iso_times(&self) -> Self::View<'_> {
        TimedRow {
            row: self,
            time_iso: self.time.iso8601(),
        }
    }
}

#[serde_with::skip_serializing_none]
#[derive(Debug, Serialize)]
pub struct IsoPosition<'a> {
    #[serde(flatten)]
    pub position: &'a account::Position,
    pub time_iso: Option<IsoTimestamp>,
    pub rollovertm_iso: Option<IsoTimestamp>,
}

impl IsoTimes for account::Position {
    type View<'a> = IsoPosition<'a>;

    fn with_iso_times(&self) -> Self::View<'_> {
        IsoPosition {
            position: self,
            time_iso: self.time.iso8601(),
            rollovertm_iso: self.rollovertm.iso8601(),
        }
    }
}

#[serde_with::skip_serializing_none]
#[derive(Debug, Serialize)]
pub struct IsoOrder<'a> {
    #[serde(flatten)]
    pub order: &'a account::Order,
    pub opentm_iso: Option<IsoTimestamp>,
    pub closetm_iso: Option<IsoTimestamp>,
    pub starttm_iso: Option<IsoTimestamp>,
    pub expiretm_iso: Option<IsoTimestamp>,
}

impl IsoTimes for account::Order {
    type View<'a> = IsoOrder<'a>;

    fn with_iso_times(&self) -> Self::View<'_> {
        IsoOrder {
            order: self,
            opentm_iso: self.opentm.iso8601(),
            closetm_iso: self.closetm.as_ref().and_then(UnixTime::iso8601),
            starttm_iso: self.starttm.as_ref().and_then(UnixTime::iso8601),
            expiretm_iso: self.expiretm.iso8601(),
        }
    }
}

pub type OrderRows<'a> =
    KeyedRows<&'a Id<account::Order>, account::IdentifiedOrder<'a, IsoOrder<'a>>>;

impl IsoTimes for account::QueriedOrders {
    type View<'a> = OrderRows<'a>;

    fn with_iso_times(&self) -> Self::View<'_> {
        self.rows_with(account::Order::with_iso_times).collect()
    }
}

impl<K: Serialize, V: IsoTimes> IsoTimes for KeyedRows<K, V> {
    type View<'a>
        = KeyedRows<&'a K, V::View<'a>>
    where
        Self: 'a;

    fn with_iso_times(&self) -> Self::View<'_> {
        self.iter()
            .map(|(key, row)| (key, row.with_iso_times()))
            .collect()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Rows<T> {
    Open(T),
    Closed(T),
    Trades(T),
    Ledger(T),
}

#[serde_with::skip_serializing_none]
#[derive(Debug, Serialize)]
pub struct Page<'a, T> {
    #[serde(flatten)]
    rows: Rows<T>,
    pub count: Option<u64>,
    pub cursor: Option<&'a account::Cursor>,
}

impl<T> Page<'_, T> {
    pub fn rows(&self) -> &T {
        match &self.rows {
            Rows::Open(rows) | Rows::Closed(rows) | Rows::Trades(rows) | Rows::Ledger(rows) => rows,
        }
    }
}

impl IsoTimes for account::OpenOrders {
    type View<'a> = Page<'a, OrderRows<'a>>;

    fn with_iso_times(&self) -> Self::View<'_> {
        Page {
            rows: Rows::Open(self.open.with_iso_times()),
            count: None,
            cursor: self.cursor.as_ref(),
        }
    }
}

impl IsoTimes for account::ClosedOrders {
    type View<'a> = Page<'a, OrderRows<'a>>;

    fn with_iso_times(&self) -> Self::View<'_> {
        Page {
            rows: Rows::Closed(self.closed.with_iso_times()),
            count: self.count,
            cursor: self.cursor.as_ref(),
        }
    }
}

impl IsoTimes for account::TradesHistory {
    type View<'a> = Page<'a, <account::QueriedFills as IsoTimes>::View<'a>>;

    fn with_iso_times(&self) -> Self::View<'_> {
        Page {
            rows: Rows::Trades(self.trades.with_iso_times()),
            count: self.count,
            cursor: self.cursor.as_ref(),
        }
    }
}

impl IsoTimes for account::Ledger {
    type View<'a> = Page<'a, <account::QueriedLedger as IsoTimes>::View<'a>>;

    fn with_iso_times(&self) -> Self::View<'_> {
        Page {
            rows: Rows::Ledger(self.ledger.with_iso_times()),
            count: self.count,
            cursor: self.cursor.as_ref(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum IsoPositions<'a> {
    ByTxid(KeyedRows<&'a Id<account::Position>, IsoPosition<'a>>),
    Consolidated(&'a [account::ConsolidatedPosition]),
}

impl IsoTimes for account::Positions {
    type View<'a> = IsoPositions<'a>;

    fn with_iso_times(&self) -> Self::View<'_> {
        match self {
            Self::ByTxid(rows) => IsoPositions::ByTxid(rows.with_iso_times()),
            Self::Consolidated(rows) => IsoPositions::Consolidated(rows),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct IsoTrades<'a> {
    pub last: &'a str,
    pub pair: &'a Pair,
    pub trades: Vec<TimedRow<'a, market::Trade>>,
}

impl IsoTimes for market::Trades {
    type View<'a> = IsoTrades<'a>;

    fn with_iso_times(&self) -> Self::View<'_> {
        IsoTrades {
            last: &self.last,
            pair: &self.pair,
            trades: self.trades.iter().map(IsoTimes::with_iso_times).collect(),
        }
    }
}

#[serde_with::skip_serializing_none]
#[derive(Debug, Serialize)]
pub struct IsoSpreads<'a> {
    pub last: &'a UnixTime,
    pub last_iso: Option<IsoTimestamp>,
    pub pair: &'a Pair,
    pub spreads: Vec<TimedRow<'a, market::Spread>>,
}

impl IsoTimes for market::Spreads {
    type View<'a> = IsoSpreads<'a>;

    fn with_iso_times(&self) -> Self::View<'_> {
        IsoSpreads {
            last: &self.last,
            last_iso: self.last.iso8601(),
            pair: &self.pair,
            spreads: self.spreads.iter().map(IsoTimes::with_iso_times).collect(),
        }
    }
}
