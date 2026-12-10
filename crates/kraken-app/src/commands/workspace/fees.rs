//! Reads an explicitly requested account fee snapshot before changing paper
//! state.

use crate::{
    cli::AppContext,
    errors::{KrakenError, Result},
    output::CommandOutput,
};
use chrono::{DateTime, Utc};
use kraken_contract::workspace::PaperFees;
use kraken_workspace::{FeeRateOverrides, WorkspaceMode};

#[derive(serde::Serialize)]
pub(super) struct Source {
    pair: String,
    as_of: DateTime<Utc>,
}

impl Source {
    pub(super) fn stamp(self, out: &mut CommandOutput) -> Result<()> {
        out.stamp_context_row(
            "Fee rates from",
            &format!("{} at {}", self.pair, self.as_of),
        );
        out.data["fee_rates_source"] = serde_json::to_value(self)?;
        Ok(())
    }
}

pub(super) enum Request {
    Local(FeeRateOverrides),
    Account(String),
}

impl Request {
    pub(super) fn new(args: PaperFees, mode: WorkspaceMode) -> Result<Self> {
        let Some(pair) = args.fee_rates_from else {
            return Ok(Self::Local(super::super::domain_bridge::fee_overrides(
                args,
            )?));
        };
        if mode != WorkspaceMode::Paper {
            return Err(KrakenError::Validation(
                "--fee-rates-from requires a paper workspace".into(),
            ));
        }
        if pair.is_empty() || pair.chars().any(char::is_whitespace) {
            return Err(KrakenError::Validation(
                "--fee-rates-from requires a nonempty Spot pair without whitespace".into(),
            ));
        }
        if kraken_types::futures::futures_product(&pair.to_ascii_uppercase()).is_some() {
            return Err(KrakenError::Validation(format!(
                "paper workspace fee rates require a Spot pair: {pair}"
            )));
        }
        Ok(Self::Account(pair))
    }

    pub(super) async fn resolve(
        self,
        ctx: &AppContext,
    ) -> Result<(FeeRateOverrides, Option<Source>)> {
        let pair = match self {
            Self::Local(fees) => return Ok((fees, None)),
            Self::Account(pair) => pair,
        };
        let report = ctx
            .venues
            .spot()
            .account()
            .fee_rates(vec![pair.clone()])
            .await?;
        let quoted = report
            .pairs()
            .first()
            .ok_or_else(|| kraken_fees::FeesError::UnknownPair(pair.clone()))?;
        Ok((
            FeeRateOverrides::try_from(quoted)?,
            Some(Source {
                pair,
                as_of: report.as_of(),
            }),
        ))
    }
}
