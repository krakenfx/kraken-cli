//! `kraken fees`: Kraken's TradeVolume reply as a fee report, each pair named
//! as the user typed it.

use super::Account;
use crate::{
    errors::{KrakenError, Result},
    venue::spot::market::{UNLISTED_PAIR, pair_names, pairs_subject},
};
use chrono::Utc;
use kraken_contract::account::FeesRequest;
use kraken_core::{PairLimits, Rejection};
use kraken_fees::{
    BudgetError, Condition, CostRequest, FeeRate, FeeReport, FeeSchedule, FeesError, Metric,
    OrderCost, PairRates, PairTerms, SpendQuote, Tier, TierInputs, TierSchedule, TopOfBook, Volume,
};
use kraken_rest::{
    Asset, Pair,
    spot::{
        account::{self as rest, FeeScheduleTier, PairFeeSchedule, TradeVolume},
        market::AssetPair,
    },
};
use kraken_types::{
    PairName,
    futures::{Perpetual, futures_product},
    normalise_slash_pair,
};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};

impl Account {
    /// Read the requested fee schedules and preserve each pair's spelling.
    pub(crate) async fn fee_rates(&self, pairs: Vec<String>) -> Result<FeeReport> {
        Ok(self.read_fees(pairs).await?.report)
    }

    /// One order's cost, read as `kraken fees --side` reads it.
    pub(crate) async fn order_cost(&self, pair: String, order: CostRequest) -> Result<OrderCost> {
        Ok(self.priced(pair, order).await?.1)
    }

    async fn read_fees(&self, pairs: Vec<String>) -> Result<FeeRead> {
        let mut spot = Vec::new();
        let mut derivatives = Vec::new();
        let mut requested = Vec::with_capacity(pairs.len());
        for typed in pairs {
            let name = if let Some(perp) = perpetual(&typed)? {
                let name = PairName::from(perp.as_str());
                derivatives.push(rest::DerivativeFeePair::from(perp));
                name
            } else {
                let spelled = normalise_slash_pair(&typed);
                let name = PairName::from(spelled.as_str());
                spot.push(Pair::from(spelled));
                name
            };
            requested.push((typed, name));
        }
        let matched = requested.iter().map(|(_, name)| name.clone()).collect();
        // TradeVolume refuses a list mixing plain Spot names and qualified
        // contracts. Each homogeneous group needs one signed request.
        let first = if spot.is_empty() && !derivatives.is_empty() {
            rest::FeePairs::Derivatives(std::mem::take(&mut derivatives))
        } else {
            rest::FeePairs::Spot(spot.into())
        };
        let reply = self.fee_volume(first, &requested).await?;
        let keys: Vec<_> = reply
            .fees
            .iter()
            .flatten()
            .map(|(key, _)| key.clone())
            .collect();
        let spot_keys: Vec<_> = keys
            .iter()
            .filter(|key| futures_product(key).is_none())
            .cloned()
            .collect();
        let catalog = self.0.market().pairs_by_keys(&spot_keys).await?;
        let mut names = key_names(&keys, &catalog);
        let mut rates = pair_rates(&reply, &names);
        if !derivatives.is_empty() {
            let extra = self
                .fee_volume(rest::FeePairs::Derivatives(derivatives), &requested)
                .await?;
            let keys: Vec<_> = extra
                .fees
                .iter()
                .flatten()
                .map(|(key, _)| key.clone())
                .collect();
            names.extend(key_names(&keys, &catalog));
            rates.extend(pair_rates(&extra, &names));
        }
        let report = FeeReport::assemble(
            Utc::now(),
            Volume::new(reply.volume, reply.currency.as_str()),
            tier_inputs(&reply)?,
            requested,
            &rates,
        )?;
        Ok(FeeRead {
            report,
            matched,
            names,
            catalog,
        })
    }

    async fn fee_volume(
        &self,
        pair: rest::FeePairs,
        requested: &[(String, PairName)],
    ) -> Result<TradeVolume> {
        let query = rest::TradeVolumeQuery {
            pair,
            fee_schedule: Some(true),
            rebase_multiplier: None,
        };
        self.0
            .sign(&query)
            .await
            .map_err(|err| name_the_pairs(err, requested, &query.pair))
    }

    /// The one pair's report and its order's cost. The book and the quote
    /// asset's decimals are read together.
    pub(crate) async fn priced(
        &self,
        pair: String,
        order: CostRequest,
    ) -> Result<(FeeReport, OrderCost)> {
        let (report, market) = self.fee_market(&pair).await?;
        let cost = OrderCost::estimate(market.fees, order, &market.terms, market.book).ok_or_else(
            || {
                KrakenError::Validation(
                    "the order is too large to price: lower the volume or the price".into(),
                )
            },
        )?;
        Ok((report, cost))
    }

    pub(crate) async fn buy_budget(
        &self,
        pair: String,
        budget: Decimal,
        limit: Option<Decimal>,
        paper: Option<(FeeSchedule, TopOfBook)>,
    ) -> Result<(Option<FeeReport>, SpendQuote)> {
        let (report, market) = if let Some((fees, book)) = paper {
            let catalog = self.0.market().named_pair(&pair, None).await?;
            let (key, entry) = catalog
                .iter()
                .next()
                .ok_or_else(|| FeesError::UnknownPair(pair.clone()))?;
            (None, self.pricing(key, entry, fees, Some(book)).await?)
        } else {
            let (report, market) = self.fee_market(&pair).await?;
            (Some(report), market)
        };
        Ok((report, market.spend(&pair, budget, limit)?))
    }

    async fn fee_market(&self, pair: &str) -> Result<(FeeReport, Pricing)> {
        FeesRequest::require_spot_pair(pair)?;
        let read = self.read_fees(vec![pair.to_owned()]).await?;
        let unknown = || KrakenError::from(FeesError::UnknownPair(pair.to_owned()));
        let name = read.matched.first().ok_or_else(unknown)?;
        let (key, _) = read
            .names
            .iter()
            .find(|(_, names)| names.contains(name))
            .ok_or_else(unknown)?;
        let fees = read.report.pairs().first().ok_or_else(unknown)?.fees();
        let entry = read.catalog.get(key).ok_or_else(unknown)?;
        let market = self.pricing(key, entry, fees, None).await?;
        Ok((read.report, market))
    }

    async fn pricing(
        &self,
        key: &str,
        entry: &AssetPair,
        fees: FeeSchedule,
        book: Option<TopOfBook>,
    ) -> Result<Pricing> {
        let unreadable = |field: &str| {
            KrakenError::Parse(format!("AssetPairs reply for {key} has no `{field}`"))
        };
        let quote_code = entry.quote.as_deref().ok_or_else(|| unreadable("quote"))?;
        let base_code = entry.base.as_deref().ok_or_else(|| unreadable("base"))?;
        let decimals =
            |field: Option<u8>, name: &str| field.map(u32::from).ok_or_else(|| unreadable(name));
        let (cost_decimals, lot_decimals) = (
            decimals(entry.cost_decimals, "cost_decimals")?,
            decimals(entry.lot_decimals, "lot_decimals")?,
        );
        let market = self.0.market();
        let quote_precision = market.asset_decimals(quote_code);
        let (book, quote_decimals) = match book {
            Some(book) => (book, quote_precision.await?),
            None => tokio::try_join!(market.top_of_book(key), quote_precision)?,
        };
        let terms = PairTerms {
            base: Asset::normalise(base_code).to_owned(),
            quote: Asset::normalise(quote_code).to_owned(),
            cost_decimals,
            quote_decimals,
            lot_decimals,
        };
        Ok(Pricing {
            fees,
            terms,
            book,
            minimum: entry.ordermin.map(|ordermin| PairLimits {
                ordermin,
                costmin: entry.costmin,
                lot_decimals,
            }),
        })
    }
}

fn perpetual(pair: &str) -> Result<Option<Perpetual>> {
    if futures_product(&pair.to_ascii_uppercase()).is_some() {
        pair.parse::<Perpetual>()
            .map(Some)
            .map_err(|err| KrakenError::Validation(err.to_string()))
    } else {
        Ok(None)
    }
}

struct Pricing {
    fees: FeeSchedule,
    terms: PairTerms,
    book: TopOfBook,
    minimum: Option<PairLimits>,
}

impl Pricing {
    fn spend(&self, pair: &str, budget: Decimal, limit: Option<Decimal>) -> Result<SpendQuote> {
        let minimum = self
            .minimum
            .as_ref()
            .ok_or_else(|| KrakenError::Parse("the pair has no order minimum".into()))?;
        SpendQuote::buy(budget, self.fees, limit, &self.terms, self.book, minimum).map_err(|err| {
            let unit = match err {
                BudgetError::BelowVolume(_) => &self.terms.base,
                BudgetError::BelowCost(_) => &self.terms.quote,
                BudgetError::OutOfRange => return KrakenError::Validation(err.to_string()),
            };
            KrakenError::Coded {
                message: format!("{err} {unit}"),
                rejection: Rejection::SpendBelowMinimum {
                    pair: pair.to_owned(),
                    limits: minimum.clone(),
                },
            }
        })
    }
}

/// One `kraken fees` read: the report, and every name and AssetPairs entry of
/// its Kraken keys.
struct FeeRead {
    report: FeeReport,
    /// The name each requested pair's row matched on, in request order.
    matched: Vec<PairName>,
    names: HashMap<String, HashSet<PairName>>,
    catalog: HashMap<String, AssetPair>,
}

/// Every name each fee row's key answers to. A key AssetPairs did not return
/// still answers to itself.
fn key_names(
    keys: &[String],
    catalog: &HashMap<String, AssetPair>,
) -> HashMap<String, HashSet<PairName>> {
    keys.iter()
        .map(|key| {
            let names = match catalog.get(key) {
                Some(pair) => pair_names(key, pair).collect(),
                None if futures_product(key).is_some() => HashSet::from([PairName::from(key.as_str())]),
                None => {
                    tracing::warn!(%key, "AssetPairs did not return a fee row's key; matching it by the key alone");
                    HashSet::from([PairName::from(key.as_str())])
                }
            };
            (key.clone(), names)
        })
        .collect()
}

/// Kraken's refusal names no pair, so it gets the pairs that were asked for:
/// `validation`, as the market reads report the same mistake.
fn name_the_pairs(
    err: KrakenError,
    requested: &[(String, PairName)],
    group: &rest::FeePairs,
) -> KrakenError {
    if requested.is_empty()
        || !matches!(&err, KrakenError::Api(message) if message.starts_with(UNLISTED_PAIR))
    {
        return err;
    }
    let derivatives = matches!(group, rest::FeePairs::Derivatives(_));
    let typed: Vec<_> = requested
        .iter()
        .filter(|(typed, _)| futures_product(&typed.to_ascii_uppercase()).is_some() == derivatives)
        .map(|(typed, _)| typed.as_str())
        .collect();
    let hint = if derivatives {
        "kraken futures instruments"
    } else {
        "kraken pairs --pair <PAIR>"
    };
    KrakenError::Validation(format!(
        "{} not a pair Kraken trades. Check it with `{hint}`.",
        pairs_subject(&typed)
    ))
}

fn tier_inputs(reply: &TradeVolume) -> Result<TierInputs> {
    let inputs = reply
        .inputs
        .as_ref()
        .ok_or_else(|| KrakenError::Parse("TradeVolume reply has no `inputs`".into()))?;
    Ok(TierInputs::new(
        inputs.domain_spot_volume_30d,
        inputs.domain_futures_volume_30d,
        inputs.domain_assets_on_platform,
    ))
}

/// Each quoted pair's rates and schedule, under every name its key answers
/// to.
fn pair_rates(
    reply: &TradeVolume,
    names: &HashMap<String, HashSet<PairName>>,
) -> HashMap<PairName, PairRates> {
    reply
        .fees
        .iter()
        .flatten()
        .flat_map(|(key, taker)| {
            let maker = reply
                .fees_maker
                .as_ref()
                .and_then(|makers| makers.get(key))
                .map(|row| FeeRate::from_percent(row.fee));
            let fees = FeeSchedule::from_quoted(FeeRate::from_percent(taker.fee), maker);
            let schedule = reply
                .schedules
                .iter()
                .flatten()
                .find(|schedule| schedule.pair == *key)
                .map(tier_schedule);
            let rates = PairRates::new(fees, schedule);
            names
                .get(key)
                .into_iter()
                .flatten()
                .map(move |name| (name.clone(), rates.clone()))
        })
        .collect()
}

fn tier_schedule(schedule: &PairFeeSchedule) -> TierSchedule {
    TierSchedule::new(schedule.tiers.iter().map(tier).collect())
}

/// Only the thresholds the public API documents become conditions.
fn tier(tier: &FeeScheduleTier) -> Tier {
    let conditions = [
        (Metric::SpotVolume30d, tier.min_spot_volume),
        (Metric::FuturesVolume30d, tier.min_futures_volume),
        (Metric::AssetsOnPlatform, tier.min_assets_on_platform),
    ]
    .into_iter()
    .filter_map(|(metric, threshold)| threshold.map(|threshold| Condition::new(metric, threshold)))
    .collect();
    let fees = FeeSchedule::new(
        FeeRate::from_percent(tier.maker_fee),
        FeeRate::from_percent(tier.taker_fee),
    );
    Tier::new(fees, conditions, tier.active == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::{
            Execute,
            test_support::{
                admitted_at, assert_output_schema, fixture, offline_ctx, output_schema, parse,
                venue_ctx,
            },
        },
        output::OwnTable,
    };
    use kraken_contract::account as args;
    use rust_decimal_macros::dec;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, method, path, query_param},
    };

    async fn mount_perpetual_volume(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .and(body_partial_json(
                json!({"pair":[{"asset":"PF_XBTUSD","aclass":"derivatives"}], "fee_schedule":true}),
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(fixture("TradeVolume-perpetual.json")),
            )
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_perpetual_alone_reads_only_its_derivatives_schedule() {
        let server = MockServer::start().await;
        mount_perpetual_volume(&server).await;
        let ctx = venue_ctx(server.uri(), "test-api-key");
        let result = parse(&["fees", "PF_XBTUSD"]).execute(&ctx).await.unwrap();
        assert_output_schema("kraken_fees", &result.data);
        let row = &result.data["pairs"][0];
        assert_eq!(row["pair"], "PF_XBTUSD");
        assert_eq!(row["maker_pct"], "0.0050");
        assert_eq!(row["taker_pct"], "0.0225");
        assert_eq!(row["next_tier"]["maker_pct"], "0.0000");
        assert_eq!(row["next_tier"]["taker_pct"], "0.0200");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn futures_cost_requests_are_refused_before_any_venue_request() {
        let server = MockServer::start().await;
        let root = tempfile::tempdir().unwrap();
        let ctx = admitted_at(&venue_ctx(server.uri(), "test-api-key"), root.path(), None);
        for args in [
            &["fees", "pf_xbtusd", "--side", "buy", "--volume", "1"][..],
            &["fees", "PF_XBTUSD", "--spend", "50"],
            &["fees", "FI_XBTUSD_251226", "--side", "buy", "--volume", "1"],
            &["fees", "ff_xbtusd_251226", "--spend", "50"],
            &["fees", "PF_", "--spend", "50"],
            &["order", "buy", "PF_XBTUSD", "--spend", "50", "--validate"],
        ] {
            let error = parse(args).execute(&ctx).await.unwrap_err();
            assert_eq!(error.category(), kraken_core::ErrorCategory::Validation);
            assert!(
                error
                    .to_string()
                    .contains("needs a spot pair such as BTC/USD"),
                "{args:?}: {error}"
            );
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn paper_spend_rejects_perpetuals_before_reading_the_book() {
        let server = MockServer::start().await;
        let root = tempfile::tempdir().unwrap();
        let venue = offline_ctx(Some(server.uri()), None);
        let account = admitted_at(&venue, root.path(), None);
        parse(&["paper", "init", "sim", "--fee-rate", "0"])
            .execute(&account)
            .await
            .unwrap();
        let paper = admitted_at(&venue, root.path(), Some("sim"));
        for args in [
            &["fees", "PF_XBTUSD", "--spend", "50"][..],
            &["fees", "pf_xbtusd", "--spend", "50"],
            &["order", "buy", "pf_xbtusd", "--spend", "50", "--validate"],
        ] {
            let error = parse(args).execute(&paper).await.unwrap_err();
            assert_eq!(
                server.received_requests().await.unwrap().len(),
                0,
                "{args:?}: {error}"
            );
            assert_eq!(error.category(), kraken_core::ErrorCategory::Validation);
            assert!(error.to_string().contains("needs a spot pair"), "{error}");
        }
    }

    #[tokio::test]
    async fn a_paper_spend_quote_reads_the_retail_pairs_limits() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .and(query_param("pair", "XBTUSD:BTNL"))
            .and(query_param("execution_venue", "bitnomial_exchange"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [], "result": {"XBTUSD:BTNL": {
                    "base": "XXBT", "quote": "ZUSD", "cost_decimals": 5,
                    "lot_decimals": 8, "ordermin": "0.00006"
                }}
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/0/public/Assets"))
            .and(query_param("asset", "ZUSD"))
            .respond_with(ResponseTemplate::new(200).set_body_json(fixture("Assets-ZUSD.json")))
            .expect(1)
            .mount(&server)
            .await;

        let ctx = offline_ctx(Some(server.uri()), None);
        let book = TopOfBook {
            bid: dec!(49999),
            ask: dec!(50000),
        };
        let fees = FeeSchedule::from_quoted(FeeRate::from_percent(Decimal::ZERO), None);
        let (report, quote) = ctx
            .venues
            .spot()
            .account()
            .buy_budget("XBT/USD:BTNL".into(), dec!(100), None, Some((fees, book)))
            .await
            .unwrap();
        assert!(report.is_none());
        assert_eq!(quote.volume, dec!(0.002));
    }

    #[tokio::test]
    async fn a_fixed_date_future_is_refused_before_any_spot_lookup() {
        let server = MockServer::start().await;
        let error = fees(&server, &["BTC/USD", "FI_XBTUSD_251226"])
            .await
            .unwrap_err();
        assert_eq!(error.category(), kraken_core::ErrorCategory::Validation);
        assert!(error.to_string().contains("FI_XBTUSD_251226"), "{error}");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn mixed_fee_rates_keep_input_order_and_the_perpetual_tier() {
        let server = MockServer::start().await;
        mount_trade_volume_matching(&server, json!({ "pair": "BTC/USD" })).await;
        mount_asset_pairs(&server).await;
        mount_perpetual_volume(&server).await;
        let mut result =
            serde_json::to_value(fees(&server, &["pf_xbtusd", "BTC/USD"]).await.unwrap()).unwrap();
        assert_output_schema("kraken_fees", &result);
        assert_eq!(result["pairs"][0]["pair"], "pf_xbtusd");
        assert_eq!(result["pairs"][0]["maker_pct"], "0.0050");
        assert_eq!(result["pairs"][0]["taker_pct"], "0.0225");
        assert!(result["pairs"][0]["next_tier"].is_object());
        assert_eq!(result["pairs"][1]["pair"], "BTC/USD");
        result["pairs"][0]["maker_pct"] = json!(0);
        assert!(jsonschema::validate(&output_schema("kraken_fees"), &result).is_err());
    }

    async fn mount_trade_volume(server: &MockServer) {
        mount_trade_volume_matching(server, json!({ "fee_schedule": true })).await;
    }

    #[test]
    fn a_spend_below_either_minimum_publishes_the_pair_limits() {
        let market = Pricing {
            fees: FeeSchedule::from_quoted(FeeRate::from_percent(Decimal::ZERO), None),
            terms: PairTerms {
                base: "BTC".into(),
                quote: "USD".into(),
                lot_decimals: 8,
                cost_decimals: 5,
                quote_decimals: 4,
            },
            book: TopOfBook {
                bid: dec!(49999),
                ask: dec!(50000),
            },
            minimum: Some(PairLimits {
                ordermin: dec!(0.00001),
                costmin: Some(dec!(1)),
                lot_decimals: 8,
            }),
        };
        for (budget, unit) in [(dec!(0.1), "BTC"), (dec!(0.75), "USD")] {
            let error = market
                .spend("XBTUSD", budget, None)
                .unwrap_err()
                .to_json_envelope();
            assert_eq!(error["error"], "validation");
            assert_eq!(error["code"], "spend_below_minimum");
            assert_eq!(error["pair"], "XBTUSD");
            assert_eq!(error["ordermin"], "0.00001");
            assert_eq!(error["costmin"], "1");
            assert_eq!(error["lot_decimals"], 8);
            assert!(error["message"].as_str().unwrap().ends_with(unit));
        }
    }

    async fn mount_trade_volume_matching(server: &MockServer, body: serde_json::Value) {
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .and(body_partial_json(body))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(fixture("TradeVolume-schedules.json")),
            )
            .expect(1)
            .mount(server)
            .await;
    }

    async fn mount_asset_pairs(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .and(query_param("pair", "AAPLxUSD"))
            .and(query_param("aclass", "tokenized_asset"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(fixture("AssetPairs-fee-keys-tokenized.json")),
            )
            .expect(1)
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .and(query_param("pair", "XXBTZUSD,USDTZUSD"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(fixture("AssetPairs-fee-keys.json")),
            )
            .expect(1)
            .mount(server)
            .await;
    }

    async fn fees(server: &MockServer, pairs: &[&str]) -> Result<FeeReport> {
        let pairs = pairs.iter().map(ToString::to_string).collect();
        venue_ctx(server.uri(), "test-api-key")
            .venues
            .spot()
            .account()
            .fee_rates(pairs)
            .await
    }

    /// TradeVolume refuses legacy legs such as `XBT/USD`, the `wsname`
    /// AssetPairs lists for XXBTZUSD, so only those legs are rewritten; each
    /// row keeps the name as typed.
    #[tokio::test]
    async fn each_slash_spelling_goes_out_with_modern_legs_under_its_typed_name() {
        for (typed, sent) in [
            ("XBT/USD", "BTC/USD"),
            ("XXBT/USD", "BTC/USD"),
            ("AAPLx/USD", "AAPLx/USD"),
        ] {
            let server = MockServer::start().await;
            mount_trade_volume_matching(&server, json!({ "pair": sent })).await;
            mount_asset_pairs(&server).await;
            let report = fees(&server, &[typed]).await.unwrap();
            let published = serde_json::to_value(&report).unwrap();
            assert_eq!(published["pairs"][0]["pair"], typed);
        }
    }

    /// Regression: Kraken keys a DOGE fee row `XDGUSD`, which answered only to
    /// `XDG` names, so `fees DOGE/USD`, the name `pairs` prints, found no rate.
    #[tokio::test]
    async fn a_doge_fee_row_answers_to_the_name_pairs_prints() {
        let server = MockServer::start().await;
        let mut volume = fixture("TradeVolume-schedules.json");
        for side in ["fees", "fees_maker"] {
            let row = volume["result"][side]["XXBTZUSD"].clone();
            volume["result"][side] = json!({ "XDGUSD": row });
        }
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .and(body_partial_json(json!({"pair": "DOGE/USD,DOGE/USD"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(volume))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .and(query_param("pair", "XDGUSD"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [], "result": {"XDGUSD": {
                    "altname": "XDGUSD", "wsname": "XDG/USD", "base": "XXDG", "quote": "ZUSD",
                    "aclass_base": "currency", "aclass_quote": "currency", "status": "online"
                }}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let report = fees(&server, &["DOGE/USD", "XDG/USD"]).await.unwrap();
        let rows = &serde_json::to_value(report).unwrap()["pairs"];
        assert_eq!(
            (&rows[0]["pair"], &rows[1]["pair"]),
            (&"DOGE/USD".into(), &"XDG/USD".into())
        );
        assert_eq!(rows[0]["maker_pct"], rows[1]["maker_pct"]);
    }

    #[tokio::test]
    async fn a_retail_alias_gets_its_own_fee_schedule_in_a_mixed_catalog() {
        let server = MockServer::start().await;
        let mut volume = fixture("TradeVolume-schedules.json");
        for side in ["fees", "fees_maker"] {
            volume["result"][side]["XBTUSD:BTNL"] = volume["result"][side]["USDTZUSD"].clone();
        }
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .and(body_partial_json(
                json!({"pair": "XBTUSD:BTNL,XBTUSD:BTNL,BTC/USD"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(volume))
            .expect(1)
            .mount(&server)
            .await;
        mount_asset_pairs(&server).await;
        let retail = &fixture("AssetPairs.execution-venues.json")["result"]["XBTUSD:BTNL"];
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .and(query_param("pair", "XBTUSD:BTNL"))
            .and(query_param("execution_venue", "bitnomial_exchange"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [], "result": {"XBTUSD:BTNL": retail}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let report = fees(&server, &["XBT/USD:BTNL", "BTC/USD:BTNL", "BTC/USD"])
            .await
            .unwrap();
        let rows = &serde_json::to_value(report).unwrap()["pairs"];
        assert_eq!(rows[0]["pair"], "XBT/USD:BTNL");
        assert_eq!(rows[0]["maker_pct"], "0.2000");
        assert_eq!(rows[1]["pair"], "BTC/USD:BTNL");
        assert_eq!(rows[1]["maker_pct"], "0.2000");
        assert_eq!(rows[2]["maker_pct"], "0.0800");
    }

    #[tokio::test]
    async fn each_pair_keeps_its_typed_name_and_kraken_rates() {
        let server = MockServer::start().await;
        mount_trade_volume(&server).await;
        mount_asset_pairs(&server).await;
        let typed = ["BTC/USD", "XBTUSD", "USDT/USD", "AAPLx/USD", "aaplxusd"];
        let report = fees(&server, &typed).await.unwrap();
        let published = serde_json::to_value(&report).unwrap();
        let pairs = &published["pairs"];
        let names: Vec<_> = (0..typed.len()).map(|i| pairs[i]["pair"].clone()).collect();
        assert_eq!(names, typed);
        assert_eq!(pairs[4]["maker_pct"], "-0.0200");
        assert_eq!(pairs[0]["maker_pct"], "0.0800");
        assert_eq!(pairs[1]["taker_pct"], "0.2000");
        assert_eq!(pairs[3]["maker_pct"], "-0.0200");
    }

    #[tokio::test]
    async fn paper_copies_exact_rates_and_refuses_a_maker_rebate() {
        let server = MockServer::start().await;
        mount_trade_volume(&server).await;
        mount_asset_pairs(&server).await;
        let report = fees(&server, &["BTC/USD", "AAPLx/USD"]).await.unwrap();
        let [spot, stock] = report.pairs() else {
            panic!("two requested pairs")
        };
        let copied = kraken_workspace::FeeRateOverrides::try_from(spot)
            .unwrap()
            .for_new_account(kraken_workspace::WorkspaceMode::Paper)
            .unwrap();
        assert_eq!(copied.maker().get().to_string(), "0.0008");
        assert_eq!(copied.taker().get().to_string(), "0.002");
        let error = kraken_workspace::FeeRateOverrides::try_from(stock)
            .unwrap_err()
            .to_string();
        assert!(error.contains("AAPLx/USD maker fee -0.0200%"));
    }

    /// The fixture account qualifies for its tier through assets on the
    /// platform, so `nextvolume` alone would overstate the distance to the
    /// next tier.
    #[tokio::test]
    async fn the_next_tier_counts_every_threshold_from_the_schedule() {
        let server = MockServer::start().await;
        mount_trade_volume(&server).await;
        mount_asset_pairs(&server).await;
        let report = fees(&server, &["BTC/USD", "USDT/USD", "AAPLx/USD"])
            .await
            .unwrap();
        let published = serde_json::to_value(&report).unwrap();
        let reached_by = &published["pairs"][0]["next_tier"]["reached_by"];
        assert_eq!(reached_by[2]["metric"], "assets_on_platform");
        assert_eq!(reached_by[2]["remaining"], "303371.00000");
        assert!(
            report.table().rows[0][4].contains("assets on platform +303371"),
            "{:?}",
            report.table().rows[0]
        );
    }

    #[tokio::test]
    async fn a_failed_pair_lookup_fails_the_command_rather_than_print_kraken_keys() {
        let server = MockServer::start().await;
        mount_trade_volume(&server).await;
        Mock::given(method("GET"))
            .and(path("/0/public/AssetPairs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": ["EQuery:Unknown asset pair"]
            })))
            .mount(&server)
            .await;
        let error = fees(&server, &["BTC/USD"]).await.unwrap_err();
        assert_output_schema("kraken_fees", &error.to_json_envelope());
        assert!(error.to_string().contains("Unknown asset pair"), "{error}");
    }

    #[test]
    fn fee_errors_publish_typed_recovery_hints() {
        let mut envelope = KrakenError::RateLimit {
            message: "too many requests".into(),
            retryable: true,
            suggestion: "wait".into(),
            docs_url: "https://docs.kraken.com".into(),
        }
        .to_json_envelope();
        assert_output_schema("kraken_fees", &envelope);
        envelope["retryable"] = json!("false");
        assert!(jsonschema::validate(&output_schema("kraken_fees"), &envelope).is_err());
    }

    /// A limit buy below the ask rests, so it is likely the maker; the taker
    /// fee rounds at BTC/USD's 5 cost decimals and the total at USD's 4.
    /// `XXBT/USD` matches no AssetPairs name, only the name sent.
    #[tokio::test]
    async fn side_and_volume_price_one_order_on_the_live_book() {
        let server = MockServer::start().await;
        mount_trade_volume(&server).await;
        mount_asset_pairs(&server).await;
        Mock::given(method("GET"))
            .and(path("/0/public/Ticker"))
            .respond_with(ResponseTemplate::new(200).set_body_json(fixture("Ticker-fee-key.json")))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/0/public/Assets"))
            .and(query_param("asset", "ZUSD"))
            .respond_with(ResponseTemplate::new(200).set_body_json(fixture("Assets-ZUSD.json")))
            .expect(1)
            .mount(&server)
            .await;
        let report = args::Fees {
            pairs: vec!["XXBT/USD".into()],
            side: Some(kraken_core::OrderSide::Buy),
            volume: Some("0.001".parse().unwrap()),
            price: Some("60000".parse().unwrap()),
            ..Default::default()
        }
        .execute(&venue_ctx(server.uri(), "test-api-key"))
        .await
        .unwrap();
        let cost = &report.data["cost"];
        assert_eq!(cost["likely_role"], "maker");
        assert_eq!(cost["fee_if_maker"], "0.0480");
        assert_eq!(cost["fee_if_taker"], "0.1200");
        assert_eq!(cost["total_if_taker"], "60.1200");
        assert_eq!(cost["fee_currency"], "USD");
    }

    #[tokio::test]
    async fn side_needs_exactly_one_pair() {
        let server = MockServer::start().await;
        let error = args::Fees {
            pairs: vec!["BTC/USD".into(), "ETH/USD".into()],
            side: Some(kraken_core::OrderSide::Sell),
            volume: Some("1".parse().unwrap()),
            ..Default::default()
        }
        .execute(&venue_ctx(server.uri(), "test-api-key"))
        .await
        .unwrap_err();
        assert_eq!(error.category(), kraken_core::ErrorCategory::Validation);
    }

    /// Kraken's refusal names no pair; the error names the ones asked for.
    #[tokio::test]
    async fn an_unknown_pair_is_named_in_kraken_s_refusal() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": ["EQuery:Unknown asset pair"]
            })))
            .mount(&server)
            .await;
        let error = fees(&server, &["NOPE/USD"]).await.unwrap_err();
        assert_eq!(error.category(), kraken_core::ErrorCategory::Validation);
        assert!(
            error
                .to_string()
                .contains("NOPE/USD is not a pair Kraken trades"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_mixed_query_names_only_the_refused_contract() {
        let server = MockServer::start().await;
        mount_trade_volume_matching(&server, json!({"pair": "BTC/USD"})).await;
        mount_asset_pairs(&server).await;
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .and(body_partial_json(
                json!({"pair":[{"asset":"PF_UNKNOWN", "aclass":"derivatives"}]}),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"error":["EQuery:Unknown asset pair"]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let err = fees(&server, &["BTC/USD", "pf_unknown"])
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("pf_unknown")
                && err.contains("kraken futures instruments")
                && !err.contains("BTC/USD"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn without_a_pair_only_the_tier_inputs_are_read() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/0/private/TradeVolume"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "error": [],
                "result": {
                    "currency": "ZUSD", "volume": "875.00000",
                    "inputs": {
                        "domain_spot_volume_30d": "875.00000",
                        "domain_futures_volume_30d": "569.00000",
                        "domain_assets_on_platform": "696629.00000"
                    }
                }
            })))
            .mount(&server)
            .await;
        Mock::given(path("/0/public/AssetPairs"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let published = serde_json::to_value(fees(&server, &[]).await.unwrap()).unwrap();
        assert_eq!(published["pairs"], json!([]));
        assert_eq!(
            published["tier_inputs"]["assets_on_platform"],
            "696629.00000"
        );
    }
}
