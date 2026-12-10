//! `kraken futures paper`: a thin adapter over [`FuturesPaper`]. Each leaf
//! converts its input, makes one facade call, and renders the result.

mod input;
mod render;

use super::Execute;
use crate::{cli::AppContext, config, errors::Result, output::CommandOutput, venue::FuturesMarket};
use kraken_contract::futures_paper::{
    Balance, BatchOrder, Buy, Cancel, CancelAll, EditOrder, Fills, FuturesPaperCommand, History,
    Init, Leverage, OrderStatus, Orders, Positions, Reset, Sell, SetLeverage, Status,
};
use kraken_paper::{
    OrderSide,
    futures::{FuturesPaper, StateFile, trade::OrderRequest, types::OrderId},
};

/// The one global futures paper account, priced off the public futures API.
/// Built after the input converts, so bad input never waits on config.
fn paper(ctx: &AppContext) -> Result<FuturesPaper<FuturesMarket>> {
    Ok(FuturesPaper::new(
        state_file()?,
        ctx.venues.futures().market(),
    ))
}

fn state_file() -> Result<StateFile> {
    Ok(StateFile::new(
        config::config_dir()?
            .join("paper")
            .join("futures_state.json"),
    ))
}

impl Execute for Init {
    async fn execute(self, _: &AppContext) -> Result<CommandOutput> {
        let terms = input::terms(self)?;
        state_file()?.init(&terms)?;
        Ok(render::terms("initialized", "Account initialized", &terms))
    }
}

impl Execute for Reset {
    async fn execute(self, _: &AppContext) -> Result<CommandOutput> {
        let update = input::terms_update(self)?;
        let terms = state_file()?.reset(update)?;
        Ok(render::terms("reset", "Account reset", &terms))
    }
}

impl Execute for Balance {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        Ok(render::balance(&paper(ctx)?.account().balance().await?))
    }
}

impl Execute for Status {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        Ok(render::status(&paper(ctx)?.account().status().await?))
    }
}

impl Execute for Positions {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        Ok(render::positions(&paper(ctx)?.account().positions().await?))
    }
}

impl Execute for Buy {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        place(input::order_request(OrderSide::Buy, self.order)?, ctx).await
    }
}

impl Execute for Sell {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        place(input::order_request(OrderSide::Sell, self.order)?, ctx).await
    }
}

async fn place(req: OrderRequest, ctx: &AppContext) -> Result<CommandOutput> {
    let (symbol, side) = (req.symbol.clone(), req.side);
    let placed = paper(ctx)?.trade().order(req).await?;
    Ok(render::placement(&symbol, side, &placed))
}

impl Execute for BatchOrder {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let batch = input::batch(&ctx.local_files.json_argument(self.orders_json).await?)?;
        Ok(render::batch(
            &paper(ctx)?.trade().order_batch(batch).await?,
        ))
    }
}

impl Execute for Orders {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        Ok(render::open_orders(&paper(ctx)?.account().open_orders()?))
    }
}

impl Execute for OrderStatus {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let id = OrderId::from(self.order_id);
        Ok(render::order_status(&paper(ctx)?.account().order(&id)?))
    }
}

impl Execute for EditOrder {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let req = input::amend_request(self);
        Ok(render::amended(
            &paper(ctx)?.trade().order_amend(req).await?,
        ))
    }
}

impl Execute for Cancel {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let req = input::cancel_request(self)?;
        Ok(render::cancelled(&paper(ctx)?.trade().cancel(&req)?))
    }
}

impl Execute for CancelAll {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let cancelled = paper(ctx)?.trade().cancel_all(self.symbol.as_deref())?;
        Ok(render::cancelled_all(&cancelled))
    }
}

impl Execute for Fills {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        Ok(render::fills(&paper(ctx)?.account().fills()?))
    }
}

impl Execute for History {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        Ok(render::history(&paper(ctx)?.account().history()?))
    }
}

impl Execute for Leverage {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let preferences = paper(ctx)?.account().leverage(self.symbol.as_deref())?;
        Ok(render::leverage_preferences(&preferences))
    }
}

impl Execute for SetLeverage {
    async fn execute(self, ctx: &AppContext) -> Result<CommandOutput> {
        let symbol = input::symbol(&self.symbol)?;
        let leverage = input::leverage(self.leverage)?;
        paper(ctx)?.trade().set_leverage(symbol.clone(), leverage)?;
        Ok(render::leverage_set(&symbol, leverage))
    }
}

delegate_execute!(FuturesPaperCommand {
    Init,
    Reset,
    Balance,
    Status,
    Buy,
    Sell,
    Orders,
    OrderStatus,
    EditOrder,
    Cancel,
    CancelAll,
    BatchOrder,
    Positions,
    Fills,
    History,
    Leverage,
    SetLeverage
});
