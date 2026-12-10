//! Spot test fixtures shared across the engine, account and facade tests.

use super::{CommandEntry, FeeRates, PaperConfig, Quotes, VenueSnapshot, account::AccountRecord};
use crate::{Quote, Rate};
use kraken_recording::{JsonlSource, Source};
use kraken_types::Symbol;
use rust_decimal::Decimal;
use std::path::Path;

pub(crate) fn rate(raw: Decimal) -> Rate {
    Rate::try_from(raw).unwrap()
}

/// No fee and no slippage, so every fill is the quote.
pub(crate) fn costless(balance: Decimal, currency: &str) -> PaperConfig {
    PaperConfig {
        balance,
        currency: currency.into(),
        fees: FeeRates::flat(Rate::ZERO),
        slippage_rate: Rate::ZERO,
    }
}

pub(crate) fn quotes(pair: &str, ask: Decimal, bid: Decimal) -> Quotes {
    Quotes::from([(Symbol::from_wire(pair).unwrap(), Quote { ask, bid })])
}

/// A complete live-mirror snapshot: no window anchor.
pub(crate) fn mirror(balances: &[(&str, Decimal)]) -> VenueSnapshot {
    VenueSnapshot {
        balances: balances
            .iter()
            .map(|&(asset, amount)| (asset.to_owned(), amount))
            .collect(),
        complete: true,
        anchor: None,
    }
}

pub(crate) fn read_journal(path: &Path) -> Vec<AccountRecord> {
    JsonlSource::open(path.to_owned())
        .unwrap()
        .read()
        .unwrap()
        .collect()
}

pub(crate) fn command(name: &str) -> CommandEntry {
    CommandEntry {
        name: name.into(),
        ..CommandEntry::default()
    }
}
