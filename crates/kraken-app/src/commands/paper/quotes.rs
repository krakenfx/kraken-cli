//! Where a spot paper account's prices come from. A live scope asks the venue;
//! a scope whose active session replays a tape folds that tape and never
//! touches the network.

use crate::{
    cli::AppContext,
    errors::{KrakenError, Result},
    venue::SpotMarket,
};
use kraken_paper::{
    Quote,
    spot::{PaperState, SpotQuotes, Valuation, account::PaperAccount},
};
use kraken_replay::ReplayQuotes;
use kraken_session::manifest::SessionManifest;
use kraken_types::VenuePair;
use kraken_workspace::session::SessionId;
use std::path::Path;

pub(crate) enum PaperQuotes {
    Live(SpotMarket),
    Replay(Box<ReplayQuotes>),
}

impl PaperQuotes {
    /// Live prices: what an account addressed from outside its scope is marked
    /// against. Only the scope's own commands ride a replay's tape.
    pub(crate) fn live(ctx: &AppContext) -> Self {
        Self::Live(ctx.venues.spot().market())
    }

    /// The quotes a scope's own commands price against: its active session's
    /// tape when that session replays one, else live prices.
    pub(crate) fn for_scope(ctx: &AppContext, scope: &Path) -> Result<Self> {
        Self::for_session(
            ctx,
            scope,
            kraken_workspace::session::active(scope)?.as_ref(),
        )
    }

    /// [`Self::for_scope`] for a caller that already read the scope's active
    /// session.
    pub(crate) fn for_session(
        ctx: &AppContext,
        scope: &Path,
        active: Option<&(SessionId, SessionManifest)>,
    ) -> Result<Self> {
        Ok(
            match replay_for_active_session(ctx.config_root()?, scope, active)? {
                Some(replay) => Self::Replay(Box::new(replay)),
                None => Self::live(ctx),
            },
        )
    }
}

/// `Some` iff the scope's active session replays a tape (its session.json
/// carries a source block). `root` holds the shared tape library.
fn replay_for_active_session(
    root: &Path,
    scope: &Path,
    active: Option<&(SessionId, SessionManifest)>,
) -> Result<Option<ReplayQuotes>> {
    let Some((session_id, manifest)) = active else {
        return Ok(None);
    };
    let Some(source) = manifest.source.clone() else {
        return Ok(None);
    };
    // An active session's window is open, so no ceiling: fold to now.
    Ok(Some(ReplayQuotes::for_run(
        root,
        scope,
        &kraken_session::session::session_dir(scope, session_id.ordinal()),
        source,
        manifest.window.ended_at,
    )?))
}

/// Each variant keeps its own policy: live prices settle best-effort, a
/// replay's fold is strict, since an unusable tape is no command's to hide.
impl SpotQuotes for PaperQuotes {
    type Error = KrakenError;

    async fn quote(&self, pair: &VenuePair) -> Result<Quote> {
        match self {
            Self::Live(live) => live.quote(pair).await,
            Self::Replay(replay) => Ok(replay.quote(pair).await?),
        }
    }

    async fn settle(&self, account: &mut PaperAccount) -> Result<()> {
        match self {
            Self::Live(live) => live.settle(account).await,
            Self::Replay(replay) => Ok(replay.settle(account).await?),
        }
    }

    async fn catch_up(&self) -> Result<()> {
        match self {
            Self::Live(live) => live.catch_up().await,
            Self::Replay(replay) => Ok(replay.catch_up().await?),
        }
    }

    async fn value(&self, state: &PaperState) -> Valuation {
        match self {
            Self::Live(live) => live.value(state).await,
            Self::Replay(replay) => replay.value(state).await,
        }
    }
}
