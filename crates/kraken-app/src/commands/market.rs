//! Public market data commands — no auth required.

use super::Execute;
use crate::{
    cli::AppContext,
    errors::Result,
    output::{CommandOutput, OutputFormat, render, render_error},
    venue::TickerSelection,
};
use kraken_contract::{
    market::{
        Assets, MarketCommand, Ohlc, Orderbook, OrderbookGrouped, Pairs, ServerTime, Spreads,
        Status, Ticker, Trades,
    },
    value_types::AssetClass,
};
use std::{future::Future, time::Duration};
use tokio::time::MissedTickBehavior;

impl Execute for Status {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().status().await?)
    }
}

impl Execute for ServerTime {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().server_time().await?)
    }
}

impl Execute for Assets {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().assets(self).await?)
    }
}

impl Execute for Pairs {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().pairs(self).await?)
    }
}

impl Execute for Ticker {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let Self {
            pairs,
            all,
            asset_class,
            watch,
        } = self;
        let selection = ticker_selection(pairs, all);
        match watch {
            Some(secs) => {
                watch_tickers(&selection, asset_class, Duration::from_secs(secs), ctx).await;
                Ok(CommandOutput::inline())
            }
            None => CommandOutput::own_table(
                &ctx.venues
                    .spot()
                    .market()
                    .tickers(&selection, asset_class)
                    .await?,
            ),
        }
    }

    /// `--watch` prints a snapshot per tick until stopped.
    fn renders_inline(&self) -> bool {
        self.watch.is_some()
    }
}

fn ticker_selection(pairs: Vec<String>, all: bool) -> TickerSelection {
    if all {
        TickerSelection::All
    } else {
        TickerSelection::Pairs(pairs)
    }
}

/// `ticker --watch`: snapshot on a fixed cadence until a shutdown signal.
async fn watch_tickers(
    selection: &TickerSelection,
    asset_class: Option<AssetClass>,
    period: Duration,
    ctx: &AppContext,
) {
    let market = &ctx.venues.spot().market();
    // Resolved on the first tick that succeeds, so a failed resolve is retried
    // like any failed tick.
    let plan = &tokio::sync::OnceCell::new();
    let format = ctx.format;
    watch_ticks(
        period,
        // Captures only references, so each tick's future borrows outside the
        // closure, which a lending `FnMut` could not express.
        move || async move {
            let tickers = match plan
                .get_or_try_init(|| market.ticker_plan(selection, asset_class))
                .await
            {
                Ok(plan) => market.planned_tickers(plan).await,
                Err(error) => Err(error),
            };
            emit_snapshot(format, tickers.and_then(|t| CommandOutput::own_table(&t)));
        },
        crate::stream::shutdown_signal(),
    )
    .await;
}

/// A failed tick never stops the loop: ticker is public data and the client
/// already retried transient failures.
fn emit_snapshot(format: OutputFormat, result: Result<CommandOutput>) {
    match result {
        Ok(out) => render(format, &out),
        Err(error) => match format {
            OutputFormat::Json => render_error(format, &error),
            OutputFormat::Table => tracing::warn!(%error, "ticker snapshot failed"),
        },
    }
}

/// Shutdown also races in-flight work, so a signal during a slow tick (client
/// retries can stretch minutes) still exits promptly.
async fn watch_ticks<Fut>(
    period: Duration,
    mut work: impl FnMut() -> Fut,
    shutdown: impl Future<Output = ()>,
) where
    Fut: Future<Output = ()>,
{
    let mut ticks = tokio::time::interval(period);
    // After an overrun, Skip fires the overdue tick once and realigns to the
    // next period multiple — no back-to-back burst of stale snapshots.
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = ticks.tick() => {}
            () = &mut shutdown => return,
        }
        tokio::select! {
            () = work() => {}
            () = &mut shutdown => return,
        }
    }
}

impl Execute for Ohlc {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().ohlc(self).await?)
    }
}

impl Execute for Orderbook {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().orderbook(self).await?)
    }
}

impl Execute for OrderbookGrouped {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::own_table(&ctx.venues.spot().market().grouped_orderbook(self).await?)
    }
}

impl Execute for Trades {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_table(
            self.timestamps.time_format,
            &ctx.venues.spot().market().trades(self).await?,
        )
    }
}

impl Execute for Spreads {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        CommandOutput::timed_table(
            self.timestamps.time_format,
            &ctx.venues.spot().market().spreads(self).await?,
        )
    }
}

delegate_execute!(MarketCommand {
    Status,
    ServerTime,
    Assets,
    Pairs,
    Ticker,
    Ohlc,
    Orderbook,
    OrderbookGrouped,
    Trades,
    Spreads
});

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::sync::Arc;
    use tokio::sync::{Notify, mpsc};

    const PERIOD: Duration = Duration::from_secs(30);

    #[test]
    fn the_watch_floor_rejects_zero_seconds() {
        let Err(err) = crate::Cli::try_parse_from(["kraken", "ticker", "BTC/USD", "--watch", "0"])
        else {
            panic!("--watch 0 must not parse");
        };
        assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[tokio::test(start_paused = true)]
    async fn watch_runs_the_work_once_per_tick() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let stop = Arc::new(Notify::new());
        let stopper = Arc::clone(&stop);
        let watcher = tokio::spawn(async move {
            watch_ticks(
                PERIOD,
                move || {
                    let tx = tx.clone();
                    async move { tx.send(tokio::time::Instant::now()).unwrap() }
                },
                async move { stopper.notified().await },
            )
            .await;
        });
        let mut ticks = Vec::new();
        for _ in 0..3 {
            ticks.push(rx.recv().await.unwrap());
        }
        stop.notify_one();
        watcher.await.unwrap();
        // Paused time only advances to timer deadlines, so per-tick work
        // shows as exact period spacing.
        assert_eq!(ticks[1] - ticks[0], PERIOD);
        assert_eq!(ticks[2] - ticks[1], PERIOD);
    }

    #[tokio::test(start_paused = true)]
    async fn watch_exits_on_shutdown_during_in_flight_work() {
        let stop = Arc::new(Notify::new());
        let stopper = Arc::clone(&stop);
        let work_started = Arc::new(Notify::new());
        let started = Arc::clone(&work_started);
        let watcher = tokio::spawn(async move {
            watch_ticks(
                PERIOD,
                move || {
                    let started = Arc::clone(&started);
                    async move {
                        started.notify_one();
                        std::future::pending::<()>().await
                    }
                },
                async move { stopper.notified().await },
            )
            .await;
        });
        work_started.notified().await;
        stop.notify_one();
        watcher.await.unwrap();
    }
}
