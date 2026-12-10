//! The shared subscribe surface of the multiplexed streaming commands
//! (`record`, `session start` and `streamd start`).

use kraken_core::{BookDepth, EventTrigger, OhlcInterval, SubscribableChannel, Users};

/// Per-channel subscribe options. Each applies only to its own channel and is
/// ignored unless that channel is requested (e.g. `event_trigger` without
/// `ticker`).
// The union of every channel's options; each field is read only by its `route`
// arm. `Default` reproduces clap's `default_value`s (Kraken's WS v2 defaults),
// so tests build the common case and the always-sent depth and interval match
// omitting them.
#[derive(
    Debug, Clone, Default, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(default)]
pub struct SubscriptionOptions {
    /// Book depth for the `book` channel (10, 25, 100, 500, 1000).
    #[arg(long, default_value = "10")]
    pub book_depth: BookDepth,
    /// Candle interval in minutes for the `ohlc` channel
    /// (1, 5, 15, 30, 60, 240, 1440, 10080, 21600).
    #[arg(long, default_value = "1")]
    pub ohlc_interval: OhlcInterval,
    /// `ticker` event trigger: `trades` (default) or `bbo`. `bbo` fires on
    /// every best-bid/offer change, not just trades — far busier on quiet
    /// venues.
    #[arg(long)]
    pub event_trigger: Option<EventTrigger>,
    /// Request an initial snapshot on subscribe, for the channels that carry
    /// one (`ticker`, `trade`, `book`, `ohlc`, `instrument`, `balances`);
    /// unset uses the server default. (`executions` snapshots via
    /// `--snap-trades`/`--snap-orders`.)
    #[arg(long)]
    pub snapshot: Option<bool>,
    /// `executions`: include last 50 trade fills in snapshot.
    #[arg(long)]
    pub snap_trades: Option<bool>,
    /// `executions`: include open orders in snapshot (default: true).
    #[arg(long)]
    pub snap_orders: Option<bool>,
    /// `executions`: stream all status transitions (default: true). When false,
    /// only open/close.
    #[arg(long)]
    pub order_status: Option<bool>,
    /// `executions`/`balances`: display xstocks in terms of underlying equity
    /// (default: true).
    #[arg(long)]
    pub rebased: Option<bool>,
    /// `executions`: include the rate-limit counter in the stream.
    #[arg(long)]
    pub ratecounter: Option<bool>,
    /// `executions`/`balances`: stream events for master and subaccounts (pass
    /// "all").
    #[arg(long)]
    pub users: Option<Users>,
}

/// `--channels` for a recording: parses every channel, so the recorder's own
/// refusal still names what it cannot record, but offers only the
/// [`SubscribableChannel::RECORDABLE`] ones in `--help`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecordableChannels;

impl clap::builder::TypedValueParser for RecordableChannels {
    type Value = SubscribableChannel;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        clap::builder::EnumValueParser::<SubscribableChannel>::new().parse_ref(cmd, arg, value)
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(
            SubscribableChannel::RECORDABLE
                .iter()
                .filter_map(clap::ValueEnum::to_possible_value),
        ))
    }
}

/// CLI `--help` footer for `streamd`, surfacing the [`SubscriptionOptions`]
/// trade-off to the user where the flags are set: the flag set is the union
/// over channels, so a channel-specific option is ignored unless its channel is
/// requested.
pub const CHANNEL_OPTIONS_NOTE: &str =
    "Channel-specific options (--event-trigger, --book-depth, --ohlc-interval, --snap-trades, \
     --snap-orders, --order-status, --ratecounter, --rebased, --users) apply only to their \
     channel and are ignored unless that channel is passed to --channels.";

/// [`CHANNEL_OPTIONS_NOTE`] for a recording, which captures only
/// [`SubscribableChannel::RECORDABLE`].
pub const RECORDING_OPTIONS_NOTE: &str =
    "Channel-specific options (--event-trigger, --book-depth, --ohlc-interval) apply only to \
     their channel and are ignored unless that channel is passed to --channels.";

/// `record` and `session start` help as the recordable channels see it: the
/// options of channels a tape cannot hold still parse, so a script that passes
/// one keeps working, but `--help` no longer offers them.
pub(crate) fn recording_help(arg: clap::Arg) -> clap::Arg {
    match arg.get_id().as_str() {
        "snapshot" => arg.help(
            "Request an initial snapshot on subscribe (ticker, trade, book, ohlc); unset uses the \
             server default",
        ),
        "snap_trades" | "snap_orders" | "order_status" | "rebased" | "ratecounter" | "users" => {
            arg.hide(true)
        }
        _ => arg,
    }
}

#[cfg(test)]
mod tests {
    use crate::command::Command;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }

    /// Hiding an option from a recording's help leaves it parsing, so a script
    /// that passes one keeps working.
    #[test]
    fn a_recording_still_parses_the_options_its_help_hides() {
        for leaf in [&["record"][..], &["session", "start"]] {
            let argv = std::iter::once("kraken")
                .chain(leaf.iter().copied())
                .chain(["--snap-trades", "true", "--users", "all"]);
            if let Err(err) = Cli::try_parse_from(argv) {
                panic!("{leaf:?}: {err}");
            }
        }
    }
}
