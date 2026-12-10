//! Typed enums (and shared `#[command(flatten)]` arg groups) for CLI arguments.

/// Wire form of a CLI value enum whose protocol string is exactly its clap
/// token. Where the REST token diverges (futures order types), the venue
/// crate's request type owns the mapping.
///
/// Implementors keep an explicit `#[value(name = ...)]` on every variant —
/// even where it matches clap's derived default — so a Rust variant rename
/// can never silently change the protocol string.
pub trait CliWire: clap::ValueEnum {
    #[expect(
        clippy::expect_used,
        reason = "to_possible_value is None only for #[value(skip)] variants; CliWire enums have \
                  none"
    )]
    fn as_wire(&self) -> String {
        self.to_possible_value()
            .expect("CLI value enums declare no skipped variants")
            .get_name()
            .to_owned()
    }
}

/// Asset class filter shared by market, account, and funding commands.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum AssetClass {
    #[value(name = "currency")]
    Currency,
    #[value(name = "tokenized_asset")]
    #[serde(rename = "tokenized_asset")]
    TokenizedAsset,
    #[value(name = "forex")]
    Forex,
}

impl CliWire for AssetClass {}

/// Which timestamp fields a Spot read publishes.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum TimeFormat {
    #[default]
    Unix,
    Iso8601,
}

// Shared by Spot reads with Unix timestamp fields.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    clap::Args,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub struct TimeOptions {
    /// Add UTC *_iso fields beside the original Unix timestamps. Zero sentinels
    /// have no ISO field; original paging cursors remain usable.
    #[arg(long, value_enum, default_value = "unix")]
    #[serde(default)]
    pub time_format: TimeFormat,
}

/// Which slice of each pair's details `pairs` returns.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum PairInfo {
    #[value(name = "info")]
    Info,
    #[value(name = "leverage")]
    Leverage,
    #[value(name = "fees")]
    Fees,
    #[value(name = "margin")]
    Margin,
}

impl CliWire for PairInfo {}

/// How an Earn strategy locks the funds allocated to it.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum LockType {
    #[value(name = "flex")]
    Flex,
    #[value(name = "bonded")]
    Bonded,
    #[value(name = "timed")]
    Timed,
    #[value(name = "instant")]
    Instant,
}

impl CliWire for LockType {}

// Flattened into every command that takes the flag, so it is declared once.
#[derive(Debug, Clone, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct RebaseOpts {
    /// Rebase multiplier for xstocks data (rebased or base).
    #[arg(long)]
    pub rebase_multiplier: Option<RebaseMultiplier>,
}

// Offset-style pagination, shared by closed-orders, trades-history and ledgers.
#[derive(Debug, Clone, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Pagination {
    /// Starting unix timestamp or ID (exclusive).
    #[arg(long)]
    pub start: Option<String>,
    /// Ending unix timestamp or ID (inclusive).
    #[arg(long)]
    pub end: Option<String>,
    /// Result offset for pagination.
    #[arg(long)]
    pub offset: Option<u64>,
    /// Omit count from result (faster for large histories).
    #[arg(long)]
    #[serde(default)]
    pub without_count: bool,
}

impl Pagination {
    /// Any window or offset requested — venue-only semantics the paper
    /// journal cannot honour, so mode routing refuses instead of ignoring.
    pub fn is_bounded(&self) -> bool {
        self.start.is_some() || self.end.is_some() || self.offset.is_some()
    }
}

/// Rebase multiplier for xstocks data.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum RebaseMultiplier {
    #[value(name = "rebased")]
    Rebased,
    #[value(name = "base")]
    Base,
}

impl CliWire for RebaseMultiplier {}

/// Which timestamp to use when filtering closed orders.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Closetime {
    #[value(name = "open")]
    Open,
    #[value(name = "close")]
    Close,
    #[value(name = "both")]
    Both,
}

impl CliWire for Closetime {}

/// Type of data to export in a report request.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ReportType {
    #[value(name = "trades")]
    Trades,
    #[value(name = "ledgers")]
    Ledgers,
}

impl CliWire for ReportType {}

/// Price levels per side for the grouped order book.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum GroupedDepth {
    #[value(name = "10")]
    #[serde(rename = "10")]
    D10,
    #[value(name = "25")]
    #[serde(rename = "25")]
    D25,
    #[value(name = "100")]
    #[serde(rename = "100")]
    D100,
    #[value(name = "250")]
    #[serde(rename = "250")]
    D250,
    #[value(name = "1000")]
    #[serde(rename = "1000")]
    D1000,
}

impl CliWire for GroupedDepth {}

/// Tick grouping within each price level of the grouped order book.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Grouping {
    #[value(name = "1")]
    #[serde(rename = "1")]
    G1,
    #[value(name = "5")]
    #[serde(rename = "5")]
    G5,
    #[value(name = "10")]
    #[serde(rename = "10")]
    G10,
    #[value(name = "25")]
    #[serde(rename = "25")]
    G25,
    #[value(name = "50")]
    #[serde(rename = "50")]
    G50,
    #[value(name = "100")]
    #[serde(rename = "100")]
    G100,
    #[value(name = "250")]
    #[serde(rename = "250")]
    G250,
    #[value(name = "500")]
    #[serde(rename = "500")]
    G500,
    #[value(name = "1000")]
    #[serde(rename = "1000")]
    G1000,
}

impl CliWire for Grouping {}

/// Price levels per side for the L3 (per-order) order book. `Full` (0) requests
/// the entire book. Numeric rather than string so the handler needs no
/// re-parse.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum L3Depth {
    #[value(name = "0")]
    #[serde(rename = "0")]
    Full,
    #[value(name = "10")]
    #[serde(rename = "10")]
    D10,
    #[value(name = "25")]
    #[serde(rename = "25")]
    D25,
    #[value(name = "100")]
    #[serde(rename = "100")]
    D100,
    #[value(name = "250")]
    #[serde(rename = "250")]
    D250,
    #[value(name = "1000")]
    #[serde(rename = "1000")]
    D1000,
}

impl L3Depth {
    pub fn as_u64(self) -> u64 {
        match self {
            Self::Full => 0,
            Self::D10 => 10,
            Self::D25 => 25,
            Self::D100 => 100,
            Self::D250 => 250,
            Self::D1000 => 1000,
        }
    }
}

/// File format for export reports.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ReportFormat {
    #[value(name = "CSV")]
    #[serde(rename = "CSV")]
    Csv,
    #[value(name = "TSV")]
    #[serde(rename = "TSV")]
    Tsv,
}

impl CliWire for ReportFormat {}

/// Trade type filter for trades-history. Kraken's tokens contain spaces; the
/// kebab-case aliases exist purely for shell ergonomics.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum TradeType {
    #[value(name = "all")]
    All,
    #[value(name = "any position", alias = "any-position")]
    #[serde(rename = "any position")]
    AnyPosition,
    #[value(name = "closed position", alias = "closed-position")]
    #[serde(rename = "closed position")]
    ClosedPosition,
    #[value(name = "closing position", alias = "closing-position")]
    #[serde(rename = "closing position")]
    ClosingPosition,
    #[value(name = "no position", alias = "no-position")]
    #[serde(rename = "no position")]
    NoPosition,
}

impl CliWire for TradeType {}

/// Contract class filter for futures trading-instruments.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ContractType {
    #[value(name = "futures_inverse")]
    #[serde(rename = "futures_inverse")]
    FuturesInverse,
    #[value(name = "futures_vanilla")]
    #[serde(rename = "futures_vanilla")]
    FuturesVanilla,
    #[value(name = "flexible_futures")]
    #[serde(rename = "flexible_futures")]
    FlexibleFutures,
}

impl CliWire for ContractType {}

/// Unit for a trailing stop's max deviation.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum TrailingUnit {
    #[value(name = "percent")]
    Percent,
    #[value(name = "quote_currency")]
    #[serde(rename = "quote_currency")]
    QuoteCurrency,
}

impl CliWire for TrailingUnit {}

// Exhaustive, so a new variant fails to compile here rather than reaching an
// engine unmapped.
impl From<TrailingUnit> for kraken_types::futures::DeviationUnit {
    fn from(unit: TrailingUnit) -> Self {
        match unit {
            TrailingUnit::Percent => Self::Percent,
            TrailingUnit::QuoteCurrency => Self::QuoteCurrency,
        }
    }
}

/// Futures order type. The clap token table is the single CLI/paper vocabulary
/// — what a user types, what the JSON output prints, and what a tool call
/// sends; the REST `orderType` token differs.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum FuturesOrderType {
    #[value(name = "market")]
    Market,
    #[value(name = "limit")]
    Limit,
    #[value(name = "post")]
    Post,
    #[value(name = "stop")]
    Stop,
    #[value(name = "take-profit")]
    TakeProfit,
    #[value(name = "ioc")]
    Ioc,
    #[value(name = "trailing-stop")]
    TrailingStop,
    #[value(name = "fok")]
    Fok,
}

impl CliWire for FuturesOrderType {}

impl std::fmt::Display for FuturesOrderType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_wire())
    }
}

/// Which price a futures trigger watches.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum TriggerSignal {
    #[value(name = "mark")]
    Mark,
    #[value(name = "index")]
    Index,
    #[value(name = "last")]
    Last,
}

impl CliWire for TriggerSignal {}

impl From<TriggerSignal> for kraken_types::futures::TriggerSignal {
    fn from(signal: TriggerSignal) -> Self {
        match signal {
            TriggerSignal::Mark => Self::Mark,
            TriggerSignal::Index => Self::Index,
            TriggerSignal::Last => Self::Last,
        }
    }
}

impl std::fmt::Display for TriggerSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_wire())
    }
}

/// A `--to` destination for a recorded stream: a durable backend, or a live
/// stdout echo.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum SinkTarget {
    /// The file-based DuckDB tape (native columnar format; independent of
    /// `-o`).
    Duckdb,
    /// The dependency-free JSONL files (always JSON lines; independent of
    /// `-o`).
    Jsonl,
    /// A live echo of the frames to stdout, rendered per `-o`/`--output`.
    Stdout,
}

/// Price levels per side of the REST L2 book: Kraken serves 1 to 500.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct BookLevels(u32);

/// The levels Kraken's `Depth` endpoint serves.
const BOOK_LEVELS: std::ops::RangeInclusive<u32> = 1..=500;

/// Why a book level count is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a level count: give a whole number from 1 to 500")]
pub struct BookLevelsError(String);

impl BookLevels {
    /// The `orderbook` command's default depth.
    pub const DEFAULT: Self = Self(25);
}

impl TryFrom<u32> for BookLevels {
    type Error = BookLevelsError;

    fn try_from(levels: u32) -> Result<Self, Self::Error> {
        BOOK_LEVELS
            .contains(&levels)
            .then_some(Self(levels))
            .ok_or_else(|| BookLevelsError(levels.to_string()))
    }
}

impl std::str::FromStr for BookLevels {
    type Err = BookLevelsError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        raw.parse::<u32>()
            .map_err(|_| BookLevelsError(raw.to_owned()))?
            .try_into()
    }
}

impl From<BookLevels> for u32 {
    fn from(levels: BookLevels) -> Self {
        levels.0
    }
}

impl std::fmt::Display for BookLevels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl schemars::JsonSchema for BookLevels {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "BookLevels".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "integer",
            "minimum": BOOK_LEVELS.start(),
            "maximum": BOOK_LEVELS.end(),
        })
    }
}

/// An outbound ledger-entry filter, as Kraken's `Ledgers` endpoint spells it.
/// Closed, unlike the ledger types a reply carries: an unknown filter is a
/// typo Kraken would refuse.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub enum LedgerTypeFilter {
    #[value(name = "all")]
    #[serde(rename = "all")]
    All,
    #[value(name = "trade")]
    #[serde(rename = "trade")]
    Trade,
    #[value(name = "deposit")]
    #[serde(rename = "deposit")]
    Deposit,
    #[value(name = "withdrawal")]
    #[serde(rename = "withdrawal")]
    Withdrawal,
    #[value(name = "transfer")]
    #[serde(rename = "transfer")]
    Transfer,
    #[value(name = "margin")]
    #[serde(rename = "margin")]
    Margin,
    #[value(name = "adjustment")]
    #[serde(rename = "adjustment")]
    Adjustment,
    #[value(name = "rollover")]
    #[serde(rename = "rollover")]
    Rollover,
    #[value(name = "credit")]
    #[serde(rename = "credit")]
    Credit,
    #[value(name = "settled")]
    #[serde(rename = "settled")]
    Settled,
    #[value(name = "staking")]
    #[serde(rename = "staking")]
    Staking,
    #[value(name = "dividend")]
    #[serde(rename = "dividend")]
    Dividend,
    #[value(name = "sale")]
    #[serde(rename = "sale")]
    Sale,
    #[value(name = "nft_rebate")]
    #[serde(rename = "nft_rebate")]
    NftRebate,
}

impl CliWire for LedgerTypeFilter {}

/// A signed percentage in the amount grammar plus an optional leading `-`: no
/// `+`, `_`, exponent or bare `.`, which `Decimal::from_str` would read as a
/// number nobody wrote (`0_01` as 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Percent(rust_decimal::Decimal);

/// [`Percent`]'s grammar as a JSON Schema `pattern`.
const PERCENT_PATTERN: &str = r"^-?[0-9]+(\.[0-9]+)?$";

/// Why a percentage is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a percentage: write digits, optionally signed with - and with a fractional \
     part, like -5 or 1.5"
)]
pub struct PercentError(String);

impl std::str::FromStr for Percent {
    type Err = PercentError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let (negative, magnitude) = match raw.strip_prefix('-') {
            Some(magnitude) => (true, magnitude),
            None => (false, raw),
        };
        let magnitude =
            kraken_types::amount::parse(magnitude).map_err(|_| PercentError(raw.to_owned()))?;
        Ok(Self(if negative { -magnitude } else { magnitude }))
    }
}

impl From<Percent> for rust_decimal::Decimal {
    fn from(percent: Percent) -> Self {
        percent.0
    }
}

impl std::fmt::Display for Percent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Serialized as the `Decimal` it holds, so a proposal reads as it did before
/// the grammar.
impl serde::Serialize for Percent {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&self.0, s)
    }
}

/// Text is held to the grammar; a JSON number is read the way `Decimal` reads
/// one, as the schema's `["string", "number"]` promises.
impl<'de> serde::Deserialize<'de> for Percent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Percent;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a percentage such as 1.5 or -5")
            }

            fn visit_str<E: serde::de::Error>(self, raw: &str) -> Result<Percent, E> {
                raw.parse().map_err(E::custom)
            }

            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Percent, E> {
                number(value)
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Percent, E> {
                number(value)
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Percent, E> {
                number(value)
            }

            /// A number that is not an integer arrives as its exact text in a
            /// map.
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Percent, A::Error> {
                serde::Deserialize::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(Percent)
            }
        }

        fn number<E: serde::de::Error, N: serde::de::IntoDeserializer<'static, E>>(
            value: N,
        ) -> Result<Percent, E> {
            serde::Deserialize::deserialize(value.into_deserializer()).map(Percent)
        }

        d.deserialize_any(Visitor)
    }
}

impl schemars::JsonSchema for Percent {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Percent".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": ["string", "number"], "pattern": PERCENT_PATTERN })
    }
}

/// The session a command reads when the caller names none: the newest.
///
/// Named once here because the clap default and the serde default must be the
/// same value — clap fills it on the command line, serde fills it for a tool
/// call, and a divergence would silently read a different session.
pub(crate) fn latest_session() -> String {
    "latest".to_owned()
}

/// The quote currency a simulated account is denominated in by default.
pub(crate) fn usd() -> String {
    "USD".to_owned()
}

/// Replay speed when the caller names none: wall-clock.
pub(crate) fn real_time() -> f64 {
    1.0
}

/// The order type a futures command assumes when the caller names none.
///
/// Shared by the live and paper futures leaves: the same default declared twice
/// is a default that can drift.
pub(crate) fn limit_order() -> FuturesOrderType {
    FuturesOrderType::Limit
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every variant's serde name must equal its clap token.
    ///
    /// Walks `value_variants()` rather than a written list, so a variant added
    /// later is covered without touching this test.
    fn clap_and_serde_agree<T: clap::ValueEnum + serde::Serialize>() {
        for variant in T::value_variants() {
            let token = variant
                .to_possible_value()
                .expect("these enums declare no skipped variants")
                .get_name()
                .to_owned();
            assert_eq!(
                serde_json::to_value(variant).expect("serialize"),
                serde_json::Value::String(token.clone()),
                "'{token}' is what a user types and what the venue understands."
            );
        }
    }

    /// The engines persist and print these tokens, so a mapping must not move
    /// one.
    #[test]
    fn every_futures_trigger_and_unit_keeps_its_token_across_the_mapping() {
        for &signal in <TriggerSignal as clap::ValueEnum>::value_variants() {
            let mapped = kraken_types::futures::TriggerSignal::from(signal);
            assert_eq!(mapped.as_str(), signal.as_wire());
        }
        for &unit in <TrailingUnit as clap::ValueEnum>::value_variants() {
            let mapped = kraken_types::futures::DeviationUnit::from(unit);
            assert_eq!(mapped.as_str(), unit.as_wire());
        }
    }

    /// Regression: a blanket kebab-case rename made proposals carry
    /// `tokenized-asset` for `tokenized_asset`, `d100` for `100`, and
    /// `any-position` for `any position` — none of which the CLI accepts, so a
    /// policy engine would have been matching on values that cannot occur.
    ///
    /// Only checkable now that one type carries both derives; while the clap
    /// tokens and the wire names lived apart, agreement was a convention.
    #[test]
    fn every_value_enum_proposes_the_token_the_cli_accepts() {
        clap_and_serde_agree::<AssetClass>();
        clap_and_serde_agree::<PairInfo>();
        clap_and_serde_agree::<LockType>();
        clap_and_serde_agree::<RebaseMultiplier>();
        clap_and_serde_agree::<Closetime>();
        clap_and_serde_agree::<ReportType>();
        clap_and_serde_agree::<GroupedDepth>();
        clap_and_serde_agree::<Grouping>();
        clap_and_serde_agree::<L3Depth>();
        clap_and_serde_agree::<ReportFormat>();
        clap_and_serde_agree::<TradeType>();
        clap_and_serde_agree::<ContractType>();
        clap_and_serde_agree::<TrailingUnit>();
        clap_and_serde_agree::<FuturesOrderType>();
        clap_and_serde_agree::<TriggerSignal>();
        clap_and_serde_agree::<SinkTarget>();
        clap_and_serde_agree::<LedgerTypeFilter>();
        clap_and_serde_agree::<crate::playground::PlaygroundTemplate>();
    }

    /// The kraken-core enums that `ws add-order` takes as flags.
    #[test]
    fn every_ws_add_order_enum_proposes_its_wire_name() {
        use kraken_core::{
            FeePreference, OrderSide, OrderType, StpType, TimeInForce, TriggerReference,
        };
        clap_and_serde_agree::<OrderSide>();
        clap_and_serde_agree::<OrderType>();
        clap_and_serde_agree::<TimeInForce>();
        clap_and_serde_agree::<TriggerReference>();
        clap_and_serde_agree::<FeePreference>();
        clap_and_serde_agree::<StpType>();
    }

    #[test]
    fn a_value_enum_decodes_from_its_wire_name() {
        let decoded: AssetClass =
            serde_json::from_str(r#""tokenized_asset""#).expect("the CLI's own token must decode");
        assert_eq!(decoded, AssetClass::TokenizedAsset);
        serde_json::from_str::<AssetClass>(r#""tokenized-asset""#)
            .expect_err("a value the CLI never accepts must not decode");
    }

    /// A closed vocabulary is refused at the parse, and the refusal lists what
    /// it takes.
    #[test]
    fn an_unknown_value_is_refused_at_parse_with_the_values_allowed() {
        use clap::Parser;

        /// A root to parse against — the real one lives in the executing crate.
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            command: crate::command::Command,
        }

        for (argv, allowed) in [
            (
                &["pairs", "--info", "bogus"][..],
                "info, leverage, fees, margin",
            ),
            (
                &["earn", "strategies", "--lock-type", "bogus"],
                "flex, bonded, timed, instant",
            ),
            (
                &["order", "buy", "BTCUSD", "1", "--asset-class", "bogus"],
                "currency, tokenized_asset, forex",
            ),
            (
                &[
                    "subaccount",
                    "transfer",
                    "USD",
                    "1",
                    "--from",
                    "a",
                    "--to",
                    "b",
                    "--asset-class",
                    "bogus",
                ],
                "currency, tokenized_asset, forex",
            ),
        ] {
            let argv = std::iter::once("kraken").chain(argv.iter().copied());
            let Err(err) = Cli::try_parse_from(argv.clone()) else {
                panic!("{:?} parsed", argv.collect::<Vec<_>>());
            };
            assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue, "{err}");
            assert!(err.to_string().contains(allowed), "{err}");
        }
    }

    /// A tool call meets the same vocabulary through the schema's enum, and
    /// its refusal lists the values too.
    #[test]
    fn an_unknown_value_in_a_tool_call_is_refused_with_the_values_allowed() {
        for (tool, arguments, allowed) in [
            (
                "kraken_pairs",
                serde_json::json!({"info": "bogus"}),
                "`info`, `leverage`, `fees`, `margin`",
            ),
            (
                "kraken_earn_strategies",
                serde_json::json!({"lock_type": ["bogus"]}),
                "`flex`, `bonded`, `timed`, `instant`",
            ),
            (
                "kraken_order_buy",
                serde_json::json!({"pair": "BTCUSD", "volume": "1", "asset_class": "bogus"}),
                "`currency`, `tokenized_asset`, `forex`",
            ),
        ] {
            let err = crate::tool::Surface::shared()
                .command(tool, arguments.as_object().cloned().expect("an object"))
                .expect_err("an unknown value is not a call");
            assert!(err.to_string().contains(allowed), "{tool}: {err}");
        }
    }
}
