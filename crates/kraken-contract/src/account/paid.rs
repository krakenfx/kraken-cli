//! Spot fee quotes and the paid-fee receipt share one CLI command.

use super::Fees;

/// A fee quote or the receipt for fees already paid.
#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[command(
    args_conflicts_with_subcommands = true,
    subcommand_precedence_over_arg = true
)]
pub struct FeeCommand {
    #[command(flatten)]
    #[serde(flatten)]
    pub quote: Fees,
    #[command(subcommand)]
    #[serde(flatten, deserialize_with = "read_action")]
    pub action: Option<FeeAction>,
}

// Serde's flattened Option<enum> treats a malformed variant as absent.
// Read the optional tag first so an invalid receipt never runs a fee quote.
fn read_action<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<FeeAction>, D::Error> {
    #[derive(serde::Deserialize)]
    struct Action {
        paid: Option<Paid>,
    }
    Ok(<Action as serde::Deserialize>::deserialize(d)?
        .paid
        .map(FeeAction::Paid))
}

#[derive(Debug, clap::Subcommand, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FeeAction {
    /// Read actual Spot fees from the account ledger by order ID or time range.
    /// Returns fee totals by currency and maker and taker base volume per
    /// order. Each receipt budgets 15 points for private API reads. Order ID
    /// lookups fit at most three separate fill windows. Extra ledger pages
    /// or asset classes can reduce that limit. Split filled orders across
    /// receipts. For a single filled order, use shorter time ranges and select
    /// the order in each result. Completed index lookups report the fill
    /// span on a budget error.
    Paid(Paid),
}

#[derive(Debug, clap::Args, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Paid {
    /// Kraken order IDs. Looks up their fills directly and reads their ledger
    /// entries. Omit when giving a time range.
    #[arg(num_args = 0.., conflicts_with_all = ["start", "end"])]
    #[serde(default)]
    pub orders: Vec<String>,
    /// Starting Unix timestamp in seconds, exclusive. Supply both bounds.
    #[arg(long, required_unless_present = "orders")]
    pub start: Option<i64>,
    /// Ending Unix timestamp in seconds, inclusive. An end of 100 includes a
    /// fill at 100.000 and excludes one at 100.250. A future end includes
    /// fills through the instant the receipt starts.
    #[arg(long, required_unless_present = "orders")]
    pub end: Option<i64>,
}

/// The scope of a paid-fee report.
pub enum PaidSelection {
    Orders(std::collections::HashSet<kraken_types::TxId>),
    Window { start: i64, end: i64 },
}

impl TryFrom<Paid> for PaidSelection {
    type Error = crate::error::InvalidRequest;

    fn try_from(args: Paid) -> Result<Self, Self::Error> {
        match (args.orders.is_empty(), args.start, args.end) {
            (false, None, None) if args.orders.iter().all(|id| !id.trim().is_empty()) => Ok(
                Self::Orders(args.orders.into_iter().map(Into::into).collect()),
            ),
            (true, Some(start), Some(end)) if 0 <= start && start < end => {
                Ok(Self::Window { start, end })
            }
            _ => Err(Self::Error::new(
                "give order IDs or both --start and --end as increasing Unix timestamps",
            )),
        }
    }
}

crate::tools! {
    /// The fee receipt under the fee quote command.
    fn fee_actions in ["account", "fees"] of FeeAction {
        Paid as "paid" => Account, ReadOnly, Spot, Tool
            where ExactlyOne(&["orders", "start"]), ExactlyOne(&["orders", "end"])
            example "kraken fees paid --start 1735689600 --end 1735776000 -o json";
    }
}
