//! Spot vocabulary shared by several endpoints. The enums Kraken grows without
//! notice carry `Unrecognized`; the rest reject a token they do not know.

use serde::{Deserialize, Serialize};

/// An asset's or pair's class. Open: Kraken adds classes as it lists products.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetClass {
    Currency,
    Equity,
    EquityPair,
    Forex,
    Nft,
    TokenizedAsset,
    Volume,
    FuturesContract,
    Derivatives,
    #[serde(untagged, deserialize_with = "crate::primitives::unrecognized")]
    Unrecognized(String),
}

/// The class a pair endpoint is scoped to. Currency pairs are each endpoint's
/// default, and Kraken refuses `currency` by name there, so it has no variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairClass {
    TokenizedAsset,
    Forex,
}

/// Which names a market-data reply keys its pairs and assets by
/// (`assetVersion`). Absent, Kraken answers with its legacy codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AssetVersion {
    /// `assetVersion=1`: display names (`DOGE/USD`, not `XDG/USD`).
    #[serde(rename = "1")]
    DisplayNames,
}

/// How a tokenized asset's balance is stated across a rebase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RebaseMultiplier {
    /// After applying the current multiplier: the default.
    Rebased,
    /// In the asset's base units.
    Base,
}

pub use kraken_types::trade::ReportedOrderType as OrderType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Pending,
    Open,
    Closed,
    Canceled,
    Expired,
    CancelRequestedWithVendor,
    PendingAmend,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeInForce {
    /// Kraken's default; an order row that omits the field is
    /// good-till-cancelled.
    #[default]
    Gtc,
    Ioc,
    Gtd,
    Fok,
    Day,
    DayExtended,
    Unknown,
}

/// The price a triggered order watches: the same tokens on REST as on WS.
pub use kraken_core::TriggerReference as Trigger;

/// A note Kraken attaches to an order row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderNote {
    Stopped,
    Touched,
    Liquidated,
    Partial,
    Creditliquidated,
    Amended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderFlag {
    /// Fee in base currency.
    Fcib,
    /// Fee in quote currency.
    Fciq,
    /// No market price protection.
    Nompp,
    /// Post-only.
    Post,
    /// Volume in quote currency.
    Viqc,
    Iceberg,
    TriggeredByAutomation,
}

/// The flags an order can be placed with; the last two only come back.
impl From<kraken_types::trade::OFlag> for OrderFlag {
    fn from(flag: kraken_types::trade::OFlag) -> Self {
        use kraken_types::trade::OFlag;
        match flag {
            OFlag::Post => Self::Post,
            OFlag::Fcib => Self::Fcib,
            OFlag::Fciq => Self::Fciq,
            OFlag::Nompp => Self::Nompp,
            OFlag::Viqc => Self::Viqc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionStatus {
    Open,
    Closed,
}

/// What moved a ledger entry. Open: Kraken adds entry types as it adds
/// products.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LedgerType {
    None,
    Trade,
    Deposit,
    Withdrawal,
    Transfer,
    Margin,
    Adjustment,
    Rollover,
    Spend,
    Receive,
    Settled,
    Credit,
    Staking,
    Reward,
    Dividend,
    Sale,
    Conversion,
    Nfttrade,
    Nftcreatorfee,
    Nftrebate,
    Custodytransfer,
    #[serde(untagged, deserialize_with = "crate::primitives::unrecognized")]
    Unrecognized(String),
}
