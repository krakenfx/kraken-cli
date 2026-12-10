//! Spot public market data, no key needed.

mod tables;

use crate::{
    errors::{KrakenError, Result},
    venue::rest_bridge,
};
use futures_util::future::try_join_all;
use kraken_contract::{
    market as args,
    value_types::{AssetClass, GroupedDepth, Grouping, PairInfo},
};
use kraken_core::{PairLimits, PairVenue};
use kraken_fees::TopOfBook;
use kraken_paper::{
    Quote,
    spot::{Quotes, SpotQuotes},
};
use kraken_rest::{
    Pair, RestError,
    spot::{
        AssetVersion, Endpoint, PairClass, Public, SpotRest,
        market::{
            self as rest, AssetPairs, Assets, Depth, GroupedBook, Ohlc, ServerTime, Spreads,
            SystemStatus, Tickers, Trades,
        },
    },
};
use kraken_types::{PairName, Symbol, VenuePair, is_tokenized_key, normalise_slash_pair};
use std::collections::{HashMap, HashSet, hash_map::Entry};

/// An empty pair list asks Ticker for the class's whole catalog.
const ALL_PAIRS: &[&str] = &[];

/// Kraken's refusal of a pair the requested asset class does not list.
pub(super) const UNLISTED_PAIR: &str = "EQuery:Unknown asset pair";

pub(crate) struct Market(pub(super) SpotRest);

/// The pairs a ticker request covers.
pub(crate) enum TickerSelection {
    /// Every tradable pair of the requested classes.
    All,
    Pairs(Vec<String>),
}

/// The Ticker requests a selection resolves to. Resolving a mixed batch costs
/// two AssetPairs calls, so `ticker --watch` resolves once and asks every tick.
pub(crate) enum TickerPlan {
    All(Option<AssetClass>),
    OneClass(AssetClass, Vec<String>),
    /// One non-empty group per class a mixed batch holds.
    PerClass(Vec<(AssetClass, Vec<String>)>),
}

impl Market {
    pub(crate) async fn status(&self) -> Result<SystemStatus> {
        Ok(self.0.query(&rest::SystemStatusQuery::default()).await?)
    }

    pub(crate) async fn server_time(&self) -> Result<ServerTime> {
        Ok(self.0.query(&rest::ServerTimeQuery::default()).await?)
    }

    pub(crate) async fn assets(&self, args: args::Assets) -> Result<Assets> {
        let args::Assets { asset, asset_class } = args;
        let query = rest::AssetsQuery {
            asset,
            aclass: asset_class.map(rest_bridge::asset_class),
        };
        Ok(self.0.query(&query).await?)
    }

    /// The order limits of `pair`; `None` when `AssetPairs` lists no
    /// `ordermin` or `lot_decimals` for it.
    pub(crate) async fn pair_limits(
        &self,
        pair: &str,
        asset_class: Option<AssetClass>,
    ) -> Result<Option<PairLimits>> {
        let catalog = self.named_pair(pair, asset_class).await?;
        Ok(catalog.iter().next().and_then(|(_, entry)| {
            Some(PairLimits {
                ordermin: entry.ordermin?,
                costmin: entry.costmin,
                lot_decimals: entry.lot_decimals?.into(),
            })
        }))
    }

    pub(crate) async fn named_pair(
        &self,
        pair: &str,
        class: Option<AssetClass>,
    ) -> Result<AssetPairs> {
        let venue = PairVenue::split_qualified(pair).map(|(_, venue)| venue);
        let key = if venue.is_some() {
            normalise_slash_pair(pair)
        } else {
            pair.to_owned()
        };
        self.pair_catalog(key, class.and_then(rest_bridge::pair_class), venue)
            .await
    }

    /// Keyed by Kraken's display names, the ones `ticker` and the streams
    /// accept.
    pub(crate) async fn pairs(&self, args: args::Pairs) -> Result<AssetPairs> {
        let args::Pairs {
            pair,
            info,
            asset_class,
            execution_venue,
        } = args;
        let query = rest::AssetPairsQuery {
            pair,
            info: info.map(pair_info),
            aclass: asset_class.and_then(rest_bridge::pair_class),
            execution_venue,
            asset_version: Some(AssetVersion::DisplayNames),
        };
        Ok(self.0.query(&query).await?)
    }

    pub(crate) async fn tickers(
        &self,
        selection: &TickerSelection,
        asset_class: Option<AssetClass>,
    ) -> Result<Tickers> {
        let plan = self.ticker_plan(selection, asset_class).await?;
        self.planned_tickers(&plan).await
    }

    /// Without an asset class, named pairs of mixed classes are classified,
    /// to be fetched per class and merged.
    pub(crate) async fn ticker_plan(
        &self,
        selection: &TickerSelection,
        asset_class: Option<AssetClass>,
    ) -> Result<TickerPlan> {
        Ok(match (selection, asset_class) {
            (TickerSelection::All, class) => TickerPlan::All(class),
            (TickerSelection::Pairs(pairs), Some(class)) => {
                TickerPlan::OneClass(class, pairs.clone())
            }
            (TickerSelection::Pairs(pairs), None) => {
                TickerPlan::PerClass(self.classify_pairs(pairs).await?)
            }
        })
    }

    pub(crate) async fn planned_tickers(&self, plan: &TickerPlan) -> Result<Tickers> {
        match plan {
            TickerPlan::All(class) => self.all_tickers(*class).await,
            TickerPlan::OneClass(class, pairs) => Ok(self.ticker_request(pairs, *class).await?),
            TickerPlan::PerClass(groups) => {
                let responses = try_join_all(
                    groups
                        .iter()
                        .map(|(class, group)| self.ticker_request(group, *class)),
                )
                .await?;
                Ok(merge_tickers(responses))
            }
        }
    }

    pub(crate) async fn ohlc(&self, args: args::Ohlc) -> Result<Ohlc> {
        let args::Ohlc {
            pair,
            interval,
            since,
            asset_class,
        } = args;
        let query = rest::OhlcQuery {
            pair: Pair::from(pair.as_str()),
            interval: interval.minutes(),
            since: since.map(|since| since.to_string()),
            asset_class: asset_class.and_then(rest_bridge::pair_class),
        };
        self.pair_page(&query, pair).await
    }

    pub(crate) async fn orderbook(&self, args: args::Orderbook) -> Result<Depth> {
        let args::Orderbook {
            pair,
            count,
            asset_class,
        } = args;
        let query = rest::DepthQuery {
            pair: Pair::from(pair),
            count: Some(count.into()),
            asset_class: asset_class.and_then(rest_bridge::pair_class),
        };
        Ok(self.0.query(&query).await?)
    }

    pub(crate) async fn grouped_orderbook(
        &self,
        args: args::OrderbookGrouped,
    ) -> Result<GroupedBook> {
        let args::OrderbookGrouped {
            pair,
            depth,
            grouping,
        } = args;
        let query = rest::GroupedBookQuery {
            pair: Pair::from(pair),
            depth: Some(grouped_depth(depth)),
            // One tick is the endpoint's default, so it is not sent.
            grouping: (grouping != Grouping::G1).then(|| ticks(grouping)),
        };
        Ok(self.0.query(&query).await?)
    }

    pub(crate) async fn trades(&self, args: args::Trades) -> Result<Trades> {
        let args::Trades {
            timestamps: _,
            pair,
            since,
            count,
            asset_class,
        } = args;
        let query = rest::TradesQuery {
            pair: Pair::from(pair.as_str()),
            since,
            count: Some(count),
            asset_class: asset_class.and_then(rest_bridge::pair_class),
        };
        self.pair_page(&query, pair).await
    }

    pub(crate) async fn spreads(&self, args: args::Spreads) -> Result<Spreads> {
        let args::Spreads {
            timestamps: _,
            pair,
            since,
            asset_class,
        } = args;
        let query = rest::SpreadsQuery {
            pair: Pair::from(pair.as_str()),
            since,
            asset_class: asset_class.and_then(rest_bridge::pair_class),
        };
        self.pair_page(&query, pair).await
    }

    /// The page names the pair as the caller spelled it, not Kraken's wire
    /// name.
    async fn pair_page<Q>(&self, query: &Q, pair: String) -> Result<Q::Response>
    where
        Q: Endpoint<Access = Public>,
        Q::Response: PairPage,
    {
        let mut page = self.0.query(query).await?;
        *page.pair_mut() = pair.into();
        Ok(page)
    }

    /// One Ticker request. Upstream scopes each to one asset class.
    async fn ticker_request<P: AsRef<str>>(
        &self,
        pairs: &[P],
        class: AssetClass,
    ) -> std::result::Result<Tickers, RestError> {
        let query = rest::TickerQuery {
            pair: pairs.iter().map(|pair| Pair::from(pair.as_ref())).collect(),
            asset_class: rest_bridge::pair_class(class),
        };
        self.0.query(&query).await
    }

    /// Live prices come from the currency market alone: a pair it does not
    /// list is refused, never priced from another class's market.
    async fn currency_tickers(&self, pairs: &[&str]) -> Result<Tickers> {
        self.ticker_request(pairs, AssetClass::Currency)
            .await
            .map_err(|err| match err {
                RestError::Rejected(code) if code.starts_with(UNLISTED_PAIR) => unpriced(pairs),
                other => other.into(),
            })
    }

    /// Currency and tokenized_asset only: forex is not enumerable.
    async fn all_tickers(&self, asset_class: Option<AssetClass>) -> Result<Tickers> {
        let classes = match asset_class {
            Some(class) => vec![class],
            None => vec![AssetClass::Currency, AssetClass::TokenizedAsset],
        };
        let per_class =
            try_join_all(classes.into_iter().map(|class| self.class_tickers(class))).await?;
        Ok(merge_tickers(per_class))
    }

    /// Every ticker of one class. Forex is only ever queried by explicit pair.
    async fn class_tickers(&self, class: AssetClass) -> Result<Tickers> {
        match class {
            AssetClass::Currency | AssetClass::TokenizedAsset => {
                Ok(self.ticker_request(ALL_PAIRS, class).await?)
            }
            // Verified live 2026-08-10: upstream silently ignores the forex
            // filter on both `Ticker` (a no-pair request returns the currency
            // set) and `AssetPairs` (`aclass=forex` returns the crypto
            // catalog), so forex pairs cannot be enumerated — only queried by
            // explicit name.
            AssetClass::Forex => Err(KrakenError::Validation(
                "forex pairs cannot be enumerated: the upstream catalog ignores the forex filter; \
                 pass explicit pairs with --asset-class forex"
                    .into(),
            )),
        }
    }

    /// The AssetPairs entry of each of Kraken's pair keys (`XXBTZUSD`,
    /// `AAPLxUSD`, `XBTUSD:BTNL`). Each AssetPairs request selects one asset
    /// class and execution venue.
    pub(crate) async fn pairs_by_keys(
        &self,
        keys: &[String],
    ) -> Result<HashMap<String, rest::AssetPair>> {
        let mut groups = HashMap::new();
        for key in keys {
            let class = is_tokenized_key(key).then_some(PairClass::TokenizedAsset);
            let venue = PairVenue::split_qualified(key).map(|(_, venue)| venue);
            groups
                .entry((class, venue))
                .or_insert_with(Vec::new)
                .push(key.as_str());
        }
        let catalogs = try_join_all(
            groups
                .into_iter()
                .map(|((class, venue), keys)| self.pair_catalog(keys.join(","), class, venue)),
        )
        .await?;
        Ok(catalogs
            .iter()
            .flat_map(AssetPairs::iter)
            .map(|(key, pair)| (key.to_owned(), pair.clone()))
            .collect())
    }

    /// The best bid and ask of one of Kraken's pair keys.
    pub(crate) async fn top_of_book(&self, key: &str) -> Result<TopOfBook> {
        let class = if is_tokenized_key(key) {
            AssetClass::TokenizedAsset
        } else {
            AssetClass::Currency
        };
        let tickers = self.ticker_request(&[key], class).await?;
        let ticker = sole_ticker(&tickers, key)?;
        Ok(TopOfBook {
            bid: ticker.bid_price,
            ask: ticker.ask_price,
        })
    }

    /// How many decimals Kraken books a quote asset at, from its own code
    /// (`ZUSD`).
    pub(crate) async fn asset_decimals(&self, code: &str) -> Result<u32> {
        let args = args::Assets {
            asset: Some(code.to_owned()),
            asset_class: None,
        };
        let assets = self.assets(args).await?;
        let (_, info) = assets
            .iter()
            .next()
            .ok_or_else(|| KrakenError::Parse(format!("Empty Assets response for {code}")))?;
        Ok(u32::from(info.decimals))
    }

    async fn pair_catalog(
        &self,
        pairs: String,
        aclass: Option<PairClass>,
        execution_venue: Option<PairVenue>,
    ) -> Result<AssetPairs> {
        let query = rest::AssetPairsQuery {
            pair: Some(pairs),
            aclass,
            execution_venue,
            ..Default::default()
        };
        Ok(self.0.query(&query).await?)
    }

    /// A mixed batch never succeeds in one Ticker call: each class present
    /// gets its own group, in a fixed order.
    async fn classify_pairs(&self, pairs: &[String]) -> Result<Vec<(AssetClass, Vec<String>)>> {
        // Two extra public AssetPairs calls (both catalogs are small) buy
        // deterministic classification; anything unmatched defaults to
        // currency, so the ~1000-pair currency catalog is never fetched.
        let catalog = |class: PairClass| rest::AssetPairsQuery {
            aclass: Some(class),
            ..rest::AssetPairsQuery::default()
        };
        let (tokenized, forex) = (
            catalog(PairClass::TokenizedAsset),
            catalog(PairClass::Forex),
        );
        let (tokenized, forex) = tokio::try_join!(self.0.query(&tokenized), self.0.query(&forex))?;
        let tokenized = catalog_symbols(&tokenized);
        let forex = catalog_symbols(&forex);

        let mut tokenized_pairs = Vec::new();
        let mut forex_pairs = Vec::new();
        let mut currency_pairs = Vec::new();
        for pair in pairs {
            match classify(pair, &tokenized, &forex) {
                AssetClass::TokenizedAsset => tokenized_pairs.push(pair.clone()),
                AssetClass::Forex => forex_pairs.push(pair.clone()),
                AssetClass::Currency => currency_pairs.push(pair.clone()),
            }
        }
        let groups = [
            (AssetClass::TokenizedAsset, tokenized_pairs),
            (AssetClass::Forex, forex_pairs),
            (AssetClass::Currency, currency_pairs),
        ];
        Ok(groups
            .into_iter()
            .filter(|(_, group)| !group.is_empty())
            .collect())
    }
}

/// The spot paper engine's quotes port: live prices from public reads only,
/// the same Ticker path `kraken order` prices market buys with.
impl SpotQuotes for Market {
    type Error = KrakenError;

    async fn quote(&self, pair: &VenuePair) -> Result<Quote> {
        let tickers = self.currency_tickers(&[pair.venue()]).await?;
        let ticker = sole_ticker(&tickers, pair.venue())?;
        Ok(Quote {
            ask: ticker.ask_price,
            bid: ticker.bid_price,
        })
    }

    /// Every pair's live ask and bid from one request, or an error when any is
    /// missing. Kraken keys its reply by its own pair names, so each pair is
    /// matched back by the symbol it names.
    async fn quotes(&self, pairs: &[VenuePair]) -> Result<Quotes> {
        if pairs.is_empty() {
            return Ok(Quotes::new());
        }
        let asked: Vec<&str> = pairs.iter().map(VenuePair::venue).collect();
        let tickers = self.currency_tickers(&asked).await?;
        let listed: Vec<(Symbol, Quote)> = tickers
            .iter()
            .filter_map(|(key, ticker)| {
                let quote = Quote {
                    ask: ticker.ask_price,
                    bid: ticker.bid_price,
                };
                Some((Symbol::from_wire(key).ok()?, quote))
            })
            .collect();
        let mut quotes = Quotes::new();
        for pair in pairs {
            let quote = listed
                .iter()
                .find(|(symbol, _)| symbol == pair.symbol())
                .map(|&(_, quote)| quote)
                .ok_or_else(|| {
                    KrakenError::Parse(format!(
                        "No ticker data for {} in batch response",
                        pair.venue()
                    ))
                })?;
            quotes.insert(pair.symbol().clone(), quote);
        }
        Ok(quotes)
    }
}

/// The ticker of a one-pair request.
fn sole_ticker<'a>(tickers: &'a Tickers, pair: &str) -> Result<&'a rest::Ticker> {
    tickers
        .values()
        .next()
        .ok_or_else(|| KrakenError::Parse(format!("Empty ticker response for {pair}")))
}

/// A page of one pair's history.
trait PairPage {
    fn pair_mut(&mut self) -> &mut Pair;
}

impl PairPage for Ohlc {
    fn pair_mut(&mut self) -> &mut Pair {
        &mut self.pair
    }
}

impl PairPage for Trades {
    fn pair_mut(&mut self) -> &mut Pair {
        &mut self.pair
    }
}

impl PairPage for Spreads {
    fn pair_mut(&mut self) -> &mut Pair {
        &mut self.pair
    }
}

/// Kraken's refusal names no pair, so a batch refusal names every pair asked.
pub(super) fn pairs_subject(pairs: &[&str]) -> String {
    match pairs {
        [pair] => format!("{pair} is"),
        _ => format!("One of {} is", pairs.join(", ")),
    }
}

fn unpriced(pairs: &[&str]) -> KrakenError {
    let subject = pairs_subject(pairs);
    KrakenError::Validation(format!(
        "{subject} not listed on Kraken's currency market, where live prices come from: xStocks \
         and forex-only pairs cannot be priced."
    ))
}

/// One map from per-class batches. A pair two batches both return is
/// unexpected; the later batch's ticker replaces the earlier one in place.
fn merge_tickers(batches: Vec<Tickers>) -> Tickers {
    let mut merged: Vec<(String, rest::Ticker)> = Vec::new();
    // `--all` merges ~1000 pairs; a position index keeps replace-in-place O(1).
    let mut position: HashMap<String, usize> = HashMap::new();
    for (pair, ticker) in batches.into_iter().flatten() {
        match position.entry(pair) {
            Entry::Occupied(seen) => {
                tracing::warn!(pair = %seen.key(), "pair returned by more than one asset-class request; keeping the last");
                merged[*seen.get()].1 = ticker;
            }
            Entry::Vacant(slot) => {
                merged.push((slot.key().clone(), ticker));
                slot.insert(merged.len() - 1);
            }
        }
    }
    merged.into_iter().collect()
}

fn classify(pair: &str, tokenized: &HashSet<PairName>, forex: &HashSet<PairName>) -> AssetClass {
    let name = PairName::from(pair);
    if tokenized.contains(&name) {
        AssetClass::TokenizedAsset
    } else if forex.contains(&name) {
        AssetClass::Forex
    } else {
        AssetClass::Currency
    }
}

/// Users write `TSLAx/USD` where the catalog key is `TSLAxUSD`. Leaves out
/// the modern `BTC/USD`: Kraken's forex catalog lists crypto pairs too, and
/// that name would send `BTC/USD` as forex.
fn catalog_symbols(catalog: &rest::AssetPairs) -> HashSet<PairName> {
    catalog
        .iter()
        .flat_map(|(key, pair)| {
            [Some(key), pair.altname.as_deref(), pair.wsname.as_deref()]
                .into_iter()
                .flatten()
                .map(PairName::from)
        })
        .collect()
}

/// The names a pair answers to: its key, its legacy aliases and its modern
/// `BASE/QUOTE` (`BTC/USD` for `XXBTZUSD`).
pub(crate) fn pair_names<'a>(
    key: &'a str,
    pair: &'a rest::AssetPair,
) -> impl Iterator<Item = PairName> + 'a {
    [Some(key), pair.altname.as_deref(), pair.wsname.as_deref()]
        .into_iter()
        .flatten()
        .map(PairName::from)
        .chain(std::iter::once(PairName::from(
            pair.published_key(key).as_str(),
        )))
}

fn pair_info(info: PairInfo) -> rest::PairInfo {
    match info {
        PairInfo::Info => rest::PairInfo::Info,
        PairInfo::Leverage => rest::PairInfo::Leverage,
        PairInfo::Fees => rest::PairInfo::Fees,
        PairInfo::Margin => rest::PairInfo::Margin,
    }
}

fn grouped_depth(depth: GroupedDepth) -> u32 {
    match depth {
        GroupedDepth::D10 => 10,
        GroupedDepth::D25 => 25,
        GroupedDepth::D100 => 100,
        GroupedDepth::D250 => 250,
        GroupedDepth::D1000 => 1000,
    }
}

fn ticks(grouping: Grouping) -> u32 {
    match grouping {
        Grouping::G1 => 1,
        Grouping::G5 => 5,
        Grouping::G10 => 10,
        Grouping::G25 => 25,
        Grouping::G50 => 50,
        Grouping::G100 => 100,
        Grouping::G250 => 250,
        Grouping::G500 => 500,
        Grouping::G1000 => 1000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{fixture, offline_ctx, parse, ticker_row};
    use clap::ValueEnum as _;
    use kraken_contract::value_types::CliWire as _;
    use rust_decimal::Decimal;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path, query_param, query_param_is_missing},
    };

    fn pair(raw: &str) -> VenuePair {
        raw.parse().unwrap()
    }

    /// Production's `aclass=forex` AssetPairs lists crypto pairs too
    /// (2026-11-19: 1435 pairs, XXBTZUSD among them).
    #[test]
    fn btc_usd_stays_a_currency_pair_though_the_forex_catalog_lists_it() {
        let forex: rest::AssetPairs = serde_json::from_value(json!({
            "XXBTZUSD": {"altname": "XBTUSD", "wsname": "XBT/USD", "base": "XXBT", "quote": "ZUSD"},
            "ZEURZUSD": {"altname": "EURUSD", "wsname": "EUR/USD", "base": "ZEUR", "quote": "ZUSD"}
        }))
        .unwrap();
        let (tokenized, forex) = (HashSet::new(), catalog_symbols(&forex));
        for spelling in ["BTC/USD", "BTCUSD"] {
            assert_eq!(
                classify(spelling, &tokenized, &forex),
                AssetClass::Currency,
                "{spelling}"
            );
        }
        assert_eq!(classify("EUR/USD", &tokenized, &forex), AssetClass::Forex);
    }

    /// A filter reaches the venue spelled exactly as the CLI documents it.
    #[test]
    fn market_arguments_and_request_values_share_a_wire_form() {
        for info in PairInfo::value_variants() {
            assert_eq!(
                serde_json::to_value(pair_info(*info)).expect("serialize"),
                info.as_wire()
            );
        }
        for depth in GroupedDepth::value_variants() {
            assert_eq!(grouped_depth(*depth).to_string(), depth.as_wire());
        }
        for step in Grouping::value_variants() {
            assert_eq!(ticks(*step).to_string(), step.as_wire());
        }
    }

    /// `pairs` asks for display names and so publishes `BTC/USD:BTNL`; the
    /// limits lookup keeps Kraken's wire key. Both rows are as Kraken answers
    /// them.
    #[tokio::test]
    async fn a_named_retail_pair_is_looked_up_on_its_execution_venue() {
        let server = MockServer::start().await;
        let retail = |key: &str, base: &str, quote: &str| {
            json!({ "error": [], "result": { key: {
                "altname": "XBTUSD:BTNL", "wsname": "XBT/USD:BTNL", "base": base, "quote": quote,
                "execution_venue": "bitnomial_exchange", "ordermin": "0.00006", "lot_decimals": 8
            }}})
        };
        for (version, answer) in [
            (Some("1"), retail("BTC/USD:BTNL", "BTC", "USD")),
            (None, retail("XBTUSD:BTNL", "XXBT", "ZUSD")),
        ] {
            let mock = Mock::given(method("GET"))
                .and(path("/0/public/AssetPairs"))
                .and(query_param("pair", "XBTUSD:BTNL"))
                .and(query_param("execution_venue", "bitnomial_exchange"));
            let mock = match version {
                Some(version) => mock.and(query_param("assetVersion", version)),
                None => mock.and(query_param_is_missing("assetVersion")),
            };
            mock.respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .expect(1)
                .mount(&server)
                .await;
        }
        let ctx = offline_ctx(Some(server.uri()), None);
        let command = crate::commands::test_support::parse(&[
            "pairs",
            "--pair",
            "XBTUSD:BTNL",
            "--execution-venue",
            "bitnomial_exchange",
        ]);
        let output = crate::commands::execute_command(&ctx, command)
            .await
            .unwrap();
        assert_eq!(
            output.data["BTC/USD:BTNL"]["execution_venue"],
            "bitnomial_exchange"
        );
        let limits = ctx
            .venues
            .spot()
            .market()
            .pair_limits("xbt/usd:btnl", None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(limits.lot_decimals, 8);
    }

    /// Kraken answers under its own keys (`XXBTZUSD`), never the caller's
    /// spelling, so each request is matched back by the symbol it names.
    #[tokio::test]
    async fn a_batch_reply_is_matched_to_each_pair_by_symbol() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/0/public/Ticker"))
            .and(query_param("pair", "XBTUSD,ETHUSD"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": {
                    "XETHZUSD": ticker_row("2001", "2000"),
                    "XXBTZUSD": ticker_row("50010", "50000"),
                }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let ctx = offline_ctx(Some(server.uri()), None);
        let quotes = ctx
            .venues
            .spot()
            .market()
            .quotes(&[pair("XBTUSD"), pair("ETH/USD")])
            .await
            .unwrap();
        assert_eq!(quotes["BTC/USD"].bid, Decimal::from(50_000));
        assert_eq!(quotes["ETH/USD"].ask, Decimal::from(2_001));
    }

    /// Regression: Kraken answers `XDGUSD` for `DOGE/USD`, which read as
    /// `XDG/USD`, so a resting DOGE paper order could never settle.
    #[tokio::test]
    async fn a_display_name_matches_the_legacy_key_kraken_answers_under() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/0/public/Ticker"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": {
                    "XDGUSD": ticker_row("0.0561", "0.0560"),
                    "XXBTZUSD": ticker_row("50010", "50000"),
                }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let ctx = offline_ctx(Some(server.uri()), None);
        let quotes = ctx
            .venues
            .spot()
            .market()
            .quotes(&[pair("DOGE/USD"), pair("BTC/USD")])
            .await
            .unwrap();
        assert_eq!(quotes["DOGE/USD"].bid, Decimal::new(560, 4));
    }

    #[tokio::test]
    async fn a_batch_missing_any_pair_is_refused_whole() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/0/public/Ticker"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": { "XXBTZUSD": ticker_row("50010", "50000") }
            })))
            .mount(&server)
            .await;
        let ctx = offline_ctx(Some(server.uri()), None);
        let err = ctx
            .venues
            .spot()
            .market()
            .quotes(&[pair("XBTUSD"), pair("ETHUSD")])
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Parse error: No ticker data for ETHUSD in batch response"
        );
    }

    #[tokio::test]
    async fn no_pairs_ask_the_venue_nothing() {
        let server = MockServer::start().await;
        let ctx = offline_ctx(Some(server.uri()), None);
        let quotes = ctx.venues.spot().market().quotes(&[]).await.unwrap();
        assert!(quotes.is_empty());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// Regression: an xStock was asked of Ticker's default class and failed
    /// with Kraken's raw code; it is refused as unpriceable instead.
    #[tokio::test]
    async fn a_pair_the_currency_market_does_not_list_is_refused_not_priced() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/0/public/Ticker"))
            .and(query_param("pair", "AAPLXUSD"))
            .and(query_param_is_missing("asset_class"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": ["EQuery:Unknown asset pair"]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let ctx = offline_ctx(Some(server.uri()), None);
        let err = ctx
            .venues
            .spot()
            .market()
            .quote(&pair("AAPLx/USD"))
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Validation error: AAPLXUSD is not listed on Kraken's currency market, where live \
             prices come from: xStocks and forex-only pairs cannot be priced."
        );
    }

    /// Regression: Kraken refuses `currency` by name on its pair endpoints
    /// (`EGeneral:Invalid arguments`), so no command sends it.
    #[tokio::test]
    async fn a_named_currency_class_reaches_no_pair_endpoint_by_name() {
        let cases: [(&[&str], &str, &str); 6] = [
            (&["pairs", "--pair", "XBTUSD"], "AssetPairs", "aclass"),
            (&["ticker", "XBTUSD"], "Ticker", "asset_class"),
            (&["ohlc", "XBTUSD"], "OHLC", "asset_class"),
            (&["orderbook", "XBTUSD"], "Depth", "asset_class"),
            (&["trades", "XBTUSD"], "Trades", "asset_class"),
            (&["spreads", "XBTUSD"], "Spread", "asset_class"),
        ];
        let server = MockServer::start().await;
        for (_, endpoint, class_key) in cases {
            Mock::given(method("GET"))
                .and(path(format!("/0/public/{endpoint}")))
                .and(query_param_is_missing(class_key))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(fixture(&format!("{endpoint}.json"))),
                )
                .expect(1)
                .mount(&server)
                .await;
        }
        let ctx = offline_ctx(Some(server.uri()), None);
        for (argv, _, _) in cases {
            let argv = [argv, &["--asset-class", "currency"]].concat();
            crate::commands::execute_command(&ctx, parse(&argv))
                .await
                .unwrap_or_else(|err| panic!("{argv:?}: {err}"));
        }
    }

    /// `ticker --watch` classifies a mixed batch once; every tick after asks
    /// Ticker alone.
    #[tokio::test]
    async fn a_resolved_ticker_plan_asks_only_ticker() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "error": [], "result": {} })),
            )
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/0/public/Ticker"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": { "XXBTZUSD": ticker_row("50010", "50000") }
            })))
            .expect(3)
            .mount(&server)
            .await;
        let ctx = offline_ctx(Some(server.uri()), None);
        let market = ctx.venues.spot().market();
        let selection = TickerSelection::Pairs(vec!["XBTUSD".into()]);
        let plan = market.ticker_plan(&selection, None).await.unwrap();
        for _ in 0..3 {
            market.planned_tickers(&plan).await.unwrap();
        }
    }
}
