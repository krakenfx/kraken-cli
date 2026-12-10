//! Resolve a fee-inclusive budget before the normal order admission and
//! placement path.

#[cfg(test)]
mod tests;

use super::{Placement, cost_request};
use crate::{
    cli::AppContext,
    commands::paper::PaperQuotes,
    errors::{KrakenError, Result},
    output::CommandOutput,
};
use kraken_contract::{
    account::FeesRequest,
    order::{Buy, OrderRequest},
    value_types::AssetClass,
};
use kraken_core::OrderSide;
use kraken_fees::{FeeReport, FeeSchedule, SpendQuote, TopOfBook};
use kraken_paper::spot::SpotQuotes as _;
use kraken_types::{PositiveAmount, VenuePair, trade::OFlag};
use kraken_workspace::{Ledger, ledger::WorkspaceLedger};
use rust_decimal::Decimal;

pub(super) async fn placement(
    mut buy: Buy,
    budget: PositiveAmount,
    ctx: &AppContext,
) -> Result<Placement> {
    if buy.volume.is_some() {
        return Err(KrakenError::Validation(
            "give either volume or spend".into(),
        ));
    }
    let (_, quote) = quote(
        ctx,
        buy.order.pair.clone(),
        budget,
        spend_price(&buy.order)?,
    )
    .await?;
    if buy.order.r#type == "limit" && buy.order.price.is_none() {
        buy.order.price = Some(quote.cost.price().into());
    }
    let request = buy.order.sized(OrderSide::Buy, quote.volume)?;
    let mut placement = Placement::new(request, buy.order)?;
    let cost = cost_request(&placement.order, placement.asset_class).ok_or_else(|| {
        KrakenError::Validation("spend requires a cash market or absolute-price limit buy".into())
    })?;
    placement.cost = Some(quote.cost.with_execution(cost.execution));
    Ok(placement)
}

pub(in crate::commands) async fn preview(
    ctx: &AppContext,
    pair: String,
    budget: PositiveAmount,
    price: Option<PositiveAmount>,
) -> Result<CommandOutput> {
    let price = price.map_or(SpendPrice::Market, |limit| {
        SpendPrice::Limit(Some(limit.into()))
    });
    let (report, quote) = quote(ctx, pair, budget, price).await?;
    if let Some(report) = report {
        return CommandOutput::own_table(&report.with_spend(quote));
    }
    let mut out = CommandOutput::own_table(&quote)?;
    if let Ledger::Simulated(workspace) = ctx.ledger()? {
        out.stamp_workspace(workspace.name().as_ref());
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum SpendPrice {
    Market,
    Limit(Option<Decimal>),
}

async fn quote(
    ctx: &AppContext,
    pair: String,
    budget: PositiveAmount,
    price: SpendPrice,
) -> Result<(Option<FeeReport>, SpendQuote)> {
    FeesRequest::require_spot_pair(&pair)?;
    let paper = match ctx.ledger()? {
        Ledger::Simulated(workspace) => Some(paper_terms(ctx, workspace, &pair, price).await?),
        _ => None,
    };
    let limit = match price {
        SpendPrice::Market => None,
        SpendPrice::Limit(limit) => limit,
    };
    ctx.venues
        .spot()
        .account()
        .buy_budget(pair, budget.into(), limit, paper)
        .await
}

async fn paper_terms(
    ctx: &AppContext,
    ws: &WorkspaceLedger,
    pair: &str,
    price: SpendPrice,
) -> Result<(FeeSchedule, TopOfBook)> {
    let manifest = ws.manifest();
    let pair: VenuePair = pair.parse()?;
    let source = PaperQuotes::for_scope(ctx, ws.scope())?;
    if matches!(source, PaperQuotes::Replay(_)) {
        return Err(KrakenError::Validation(
            "budget sizing needs venue lot limits absent from replay tapes; give a base volume"
                .into(),
        ));
    }
    let quote = source.quote(&pair).await?;
    let rates = manifest.fees;
    let percent = |rate: kraken_paper::Rate| {
        kraken_fees::FeeRate::from_percent(rate.get() * Decimal::ONE_HUNDRED)
    };
    let fees = kraken_fees::FeeSchedule::new(percent(rates.maker()), percent(rates.taker()));
    let ask = if matches!(price, SpendPrice::Market) {
        quote
            .ask
            .checked_mul(Decimal::ONE + manifest.slippage_rate)
            .ok_or_else(|| KrakenError::Validation("paper buy price is too large".into()))?
    } else {
        quote.ask
    };
    Ok((
        fees,
        kraken_fees::TopOfBook {
            bid: quote.bid,
            ask,
        },
    ))
}

fn spend_price(args: &OrderRequest) -> Result<SpendPrice> {
    let invalid = || {
        KrakenError::Validation(
            "spend requires a cash market or absolute-price limit buy with the fee in quote \
             currency"
                .into(),
        )
    };
    let flags = args.flags()?;
    if args.leverage.is_some()
        || args.asset_class == Some(AssetClass::Forex)
        || flags.iter().any(|f| matches!(f, OFlag::Viqc | OFlag::Fcib))
    {
        return Err(invalid());
    }
    match (args.r#type.as_str(), args.price) {
        ("market", None) => Ok(SpendPrice::Market),
        ("limit", None) if flags.contains(&OFlag::Post) => Err(KrakenError::Validation(
            "give an explicit --price for a post-only spend buy".into(),
        )),
        ("limit", None) => Ok(SpendPrice::Limit(None)),
        ("limit", Some(price)) => price
            .absolute()
            .filter(|price| *price > Decimal::ZERO)
            .map(|price| SpendPrice::Limit(Some(price)))
            .ok_or_else(invalid),
        _ => Err(invalid()),
    }
}
