//! The live allocation gate: whether a live workspace may place an order.
//! Kraken does not enforce the allocation and another tool on the key can spend
//! it, so each refusal names the numbers rather than a venue-side limit.

use crate::{
    WorkspaceName,
    backing::{AccountBehind, Backing, BackingStatus},
    ledger::WorkspaceLedger,
    session::VenueOrder,
};
use kraken_core::OrderSide;
use kraken_paper::{
    MoneyError,
    spot::{PaperOrder, PaperState},
    validate_money,
};
use kraken_types::{Legs, VenuePair};
use rust_decimal::Decimal;
use serde::Serialize;
use std::{collections::BTreeMap, fmt};

/// An order as a workspace ledger books it.
#[derive(Debug, Clone)]
pub struct LedgerOrder {
    pub side: OrderSide,
    pub pair: VenuePair,
    pub volume: Decimal,
    /// `None` at the market.
    pub limit: Option<Decimal>,
}

impl LedgerOrder {
    fn legs(&self) -> Legs<'_> {
        self.pair.symbol().legs(self.side)
    }
}

/// How much of the venue's view a fold of a live ledger adopted.
#[derive(Debug, Clone)]
pub struct Reconciliation {
    /// False when the venue could not be reached, or answered for only some
    /// of the orders asked about. Callers disclose it rather than hide it.
    pub complete: bool,
    pub unfolded: UnfoldedFills,
}

impl Reconciliation {
    /// A fold that never ran to the end: nothing it read can be vouched for.
    pub fn unconfirmed() -> Self {
        Self {
            complete: false,
            unfolded: UnfoldedFills::default(),
        }
    }
}

/// Per txid, what a still-open order may have acquired at the venue when the
/// fold read it. The ledger has no partial-fill event and books a fill only
/// when its order closes, so these are real funds it does not show yet.
#[derive(Debug, Clone, Default)]
pub struct UnfoldedFills(BTreeMap<String, Unfolded>);

/// What the fold read of one open order that had not closed.
#[derive(Debug, Clone)]
enum Unfolded {
    /// The venue answered: the order had executed this much of `asset`.
    Filled { asset: String, amount: Decimal },
    /// The venue did not answer, so the order may have acquired all it can.
    Unanswered,
}

impl UnfoldedFills {
    /// What the orders still in `open_orders` may have acquired of `asset`. An
    /// order folded since the read is in the ledger already, so it counts
    /// once, and one placed since was never asked about, so it adds nothing.
    pub fn of(&self, asset: &str, open_orders: &[PaperOrder]) -> Decimal {
        open_orders
            .iter()
            .filter_map(|order| match self.0.get(order.id.as_str())? {
                Unfolded::Filled {
                    asset: acquired,
                    amount,
                } => (acquired == asset).then_some(*amount),
                Unfolded::Unanswered => acquirable(order, asset),
            })
            .fold(Decimal::ZERO, Decimal::saturating_add)
    }

    /// What the venue said `order` had executed while still open, booked as
    /// its fill would be.
    pub fn record(&mut self, order: &PaperOrder, state: &VenueOrder) {
        if state.volume_executed <= Decimal::ZERO {
            return;
        }
        let legs = order.legs();
        self.0.insert(
            order.id.to_string(),
            Unfolded::Filled {
                asset: legs.acquired().to_owned(),
                amount: legs
                    .book(state.volume_executed, state.cost, state.fee)
                    .acquired,
            },
        );
    }

    pub fn record_unanswered(&mut self, order: &PaperOrder) {
        self.0.insert(order.id.to_string(), Unfolded::Unanswered);
    }
}

/// The most `order` can still pay into `asset`. A market sell's proceeds are
/// unknown until its fill folds, so it adds nothing.
fn acquirable(order: &PaperOrder, asset: &str) -> Option<Decimal> {
    let legs = order.legs();
    if legs.acquired() != asset {
        return None;
    }
    legs.acquirable(order.volume, order.limit_price())
}

/// What a live workspace may spend, as the venue last showed its slice.
#[derive(Debug, Clone)]
pub struct LiveAllocation {
    workspace: WorkspaceName,
    backing: Backing,
    fold: Reconciliation,
}

impl LiveAllocation {
    /// The claim is the ledger's balance of the allocation asset, reservations
    /// included, not the nominal capital: a fill moves its money out of the
    /// account, while a resting buy's quote stays in it until it fills.
    pub fn levelled(
        workspace: &WorkspaceLedger,
        ledger: &PaperState,
        behind: &AccountBehind,
        fold: Reconciliation,
    ) -> Self {
        let claim = ledger.balance(&workspace.manifest().currency);
        Self::new(workspace.name().clone(), behind.backing(claim), fold)
    }

    /// A gate over a backing the caller already measured.
    pub fn new(workspace: WorkspaceName, backing: Backing, fold: Reconciliation) -> Self {
        Self {
            workspace,
            backing,
            fold,
        }
    }

    pub fn workspace(&self) -> &WorkspaceName {
        &self.workspace
    }

    pub fn backing(&self) -> &Backing {
        &self.backing
    }

    /// False when the venue could not confirm every mirrored order.
    pub fn reconciled(&self) -> bool {
        self.fold.complete
    }

    /// What `ledger` holds of the allocation asset free of reservations: the
    /// figure an agent sizes its next order against.
    pub fn spendable(&self, ledger: &PaperState) -> Decimal {
        ledger.available_balance(&self.backing.asset)
    }

    /// The refusals no price enters: the backing, then the money guard. An
    /// unbacked allocation still admits the exit, whichever side acquires the
    /// allocated asset: buying BTC back is the exit from a BTC allocation.
    pub fn screen(&self, order: LedgerOrder) -> Result<Screened, Refusal> {
        let exit = order
            .legs()
            .acquired()
            .eq_ignore_ascii_case(&self.backing.asset);
        if !exit {
            self.ensure_backed()?;
        }
        validate_money(order.volume, "Volume")?;
        // A sell spends its own volume, so no price enters its check.
        let valuation = match (order.legs().commitment(order.volume, None), order.limit) {
            (Some(_), limit) => limit,
            (None, Some(limit)) => {
                validate_money(limit, "Price")?;
                Some(limit)
            }
            (None, None) => return Ok(Screened::AtMarket(AtMarket { order, exit })),
        };
        Ok(Screened::Priced(Priced {
            order,
            exit,
            valuation,
        }))
    }

    /// `ledger` must be the one the order lands on, read under its writer lock,
    /// so two orders cannot pass against one snapshot. Fee-free like the
    /// ledger's reservation: a simulated fee would refuse what the venue takes.
    pub fn admit(&self, order: &Priced, ledger: &PaperState) -> Result<Admitted, Refusal> {
        let admitted = Admitted {
            valuation: order.valuation,
        };
        let legs = order.order.legs();
        // Only an exit market buy whose ask was unreadable gets here unpriced.
        let Some(required) = legs.commitment(order.order.volume, order.valuation) else {
            return Ok(admitted);
        };
        let funding = legs.spent();
        let available = if order.exit {
            self.exit_funds(ledger, funding)
        } else {
            ledger.available_balance(funding)
        };
        if required > available {
            return Err(Refusal::Budget {
                workspace: self.workspace.clone(),
                funding: funding.to_owned(),
                // Normalized so 60000.0 reads, and serializes, as 60000.
                available: available.normalize(),
                required: required.normalize(),
                reconciled: self.reconciled(),
                exit: order.exit,
            });
        }
        if order.exit && !self.reconciled() {
            tracing::warn!(
                workspace = %self.workspace,
                pair = %order.order.pair.symbol(),
                "exit checked against all that unanswered open orders can acquire: the venue \
                 could not confirm the ledger"
            );
        }
        Ok(admitted)
    }

    /// An unreadable balance fails the same direction as an over-allocated
    /// one: `workspace create` refuses an allocation it cannot verify, and
    /// letting orders spend against one would make the outage the loophole.
    fn ensure_backed(&self) -> Result<(), Refusal> {
        let workspace = || self.workspace.clone();
        let backing = || Box::new(self.backing.clone());
        match self.backing.status {
            BackingStatus::Backed => Ok(()),
            BackingStatus::OverAllocated => Err(Refusal::OverAllocated {
                workspace: workspace(),
                backing: backing(),
            }),
            BackingStatus::Unverified => Err(Refusal::Unverified {
                workspace: workspace(),
                backing: backing(),
            }),
        }
    }

    /// An exit may also spend what open orders will pay in, never more: selling
    /// what the ledger does not hold would spend the rest of the account.
    fn exit_funds(&self, ledger: &PaperState, asset: &str) -> Decimal {
        let pending = self.fold.unfolded.of(asset, ledger.open_orders());
        // Clamping before the pending fills are added would let each resting
        // exit spend the same fill again.
        (ledger.balance(asset) + pending - ledger.reserved(asset)).max(Decimal::ZERO)
    }
}

/// An order past the checks no price enters.
#[derive(Debug)]
pub enum Screened {
    /// Its spend is known: a limit buy's at its own price, a sell's volume.
    Priced(Priced),
    /// A market buy, whose spend is the venue's to price.
    AtMarket(AtMarket),
}

/// A market buy waiting for the venue's ask.
#[derive(Debug)]
pub struct AtMarket {
    order: LedgerOrder,
    exit: bool,
}

impl AtMarket {
    pub fn pair(&self) -> &VenuePair {
        &self.order.pair
    }

    /// Fails closed without a usable `ask`, so an unpriceable order cannot
    /// bypass the budget. An exit goes unchecked and unreserved instead:
    /// pricing must never refuse the way out.
    pub fn at<E>(self, ask: Result<Decimal, E>) -> Result<Priced, E>
    where
        E: From<MoneyError> + fmt::Display,
    {
        let usable = ask.and_then(|ask| {
            validate_money(ask, "Ask")?;
            Ok(ask)
        });
        let valuation = match usable {
            Ok(ask) => Some(ask),
            Err(err) if self.exit => {
                tracing::warn!(
                    %err,
                    pair = %self.order.pair.symbol(),
                    "exit market buy unchecked and unreserved: ask unreadable"
                );
                None
            }
            Err(err) => return Err(err),
        };
        Ok(Priced {
            order: self.order,
            exit: self.exit,
            valuation,
        })
    }
}

/// An order whose spend the gate can check against a ledger.
#[derive(Debug)]
pub struct Priced {
    order: LedgerOrder,
    /// Whether it acquires the allocated asset.
    exit: bool,
    valuation: Option<Decimal>,
}

/// An order the gate let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Admitted {
    valuation: Option<Decimal>,
}

impl Admitted {
    /// What the ledger reserves the order at: a limit's own price, or the ask
    /// a market buy was admitted at. `None` when nothing priced it.
    pub fn valuation(&self) -> Option<Decimal> {
        self.valuation
    }
}

/// Why the gate refused an order before the venue saw it. The serialized tag
/// and fields ride the refusal's error envelope, so agents route on them; no
/// field may be named `error` or `message`.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "refusal", rename_all = "snake_case")]
pub enum Refusal {
    #[error(
        "workspace '{workspace}' is over-allocated, so it will not spend more {asset}: {summary}. \
         An order that pays {asset} back into the workspace by closing a position it holds is \
         still allowed; otherwise move funds into the account until it covers the allocation.",
        asset = .backing.asset,
        summary = .backing.summary()
    )]
    OverAllocated {
        workspace: WorkspaceName,
        backing: Box<Backing>,
    },
    #[error(
        "workspace '{workspace}' cannot verify the account behind its allocation, so it will not \
         spend more {asset}: {summary}. An order that pays {asset} back into the workspace by \
         closing a position it holds is still allowed; fix what the summary names — \
         credentials, venue connectivity, or an unreadable workspace — then retry.",
        asset = .backing.asset,
        summary = .backing.summary()
    )]
    Unverified {
        workspace: WorkspaceName,
        backing: Box<Backing>,
    },
    /// The order spends more of `funding` than the ledger holds free of
    /// reservations, or for an exit, than open orders can still pay in.
    #[error(
        "Insufficient {funding} in live workspace '{workspace}': available {available}, required \
         {required}. The workspace spends only its own allocation ledger; reduce the order or \
         cancel resting orders to free reserves.{note}",
        note = available_note(*.exit, *.reconciled)
    )]
    #[serde(rename = "allocation_budget")]
    Budget {
        workspace: WorkspaceName,
        /// The asset the order spends: a pair leg, not necessarily the
        /// allocation currency.
        funding: String,
        #[serde(with = "rust_decimal::serde::str")]
        available: Decimal,
        #[serde(with = "rust_decimal::serde::str")]
        required: Decimal,
        reconciled: bool,
        #[serde(skip)]
        exit: bool,
    },
    /// Not a gate refusal: its own error, never serialized.
    #[error(transparent)]
    #[serde(skip)]
    Money(#[from] MoneyError),
}

/// What a funds refusal's `available` counts. An exit's figure is a bound
/// over open orders, not a ledger balance that can go stale.
fn available_note(exit: bool, reconciled: bool) -> &'static str {
    match (exit, reconciled) {
        (true, _) => {
            " This order is an exit, so available includes what open orders have filled or can \
             still acquire."
        }
        (false, false) => {
            " The ledger could not be fully confirmed against the venue, so the available figure \
             may be stale."
        }
        (false, true) => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backing::Claims,
        session::{OrderProgress, VenueOrder},
    };
    use kraken_paper::{OrderId, spot::PaperOrderType};
    use rust_decimal_macros::dec;

    /// A gate over a fully reconciled `asset` allocation whose account holds
    /// `held` against a claim of 100.
    fn gate(asset: &str, held: Decimal) -> LiveAllocation {
        let backing = Backing::evaluate(asset, dec!(100), Claims::known(dec!(0)), Some(held));
        let fold = Reconciliation {
            complete: true,
            unfolded: UnfoldedFills::default(),
        };
        LiveAllocation::new("prod".parse().unwrap(), backing, fold)
    }

    fn limit(side: OrderSide, pair: &str, volume: Decimal) -> LedgerOrder {
        LedgerOrder {
            side,
            pair: pair.parse().unwrap(),
            volume,
            limit: Some(dec!(50000)),
        }
    }

    fn is_over_allocated(screened: Result<Screened, Refusal>) -> bool {
        matches!(screened, Err(Refusal::OverAllocated { .. }))
    }

    fn budget_refusal(exit: bool, reconciled: bool) -> String {
        Refusal::Budget {
            workspace: "prod".parse().unwrap(),
            funding: "USD".into(),
            available: dec!(100),
            required: dec!(300),
            reconciled,
            exit,
        }
        .to_string()
    }

    /// An exit's figure is a bound over open orders, never a stale balance,
    /// whether or not the ledger was confirmed.
    #[test]
    fn an_exit_refusal_says_its_figure_counts_open_orders() {
        let exit = " This order is an exit, so available includes what open orders have filled or \
                    can still acquire.";
        assert!(budget_refusal(true, true).ends_with(exit));
        assert!(budget_refusal(true, false).ends_with(exit));
    }

    #[test]
    fn an_unconfirmed_spend_refusal_says_its_figure_may_be_stale() {
        assert!(budget_refusal(false, false).ends_with(
            " The ledger could not be fully confirmed against the venue, so the available figure \
             may be stale."
        ));
    }

    #[test]
    fn a_confirmed_spend_refusal_adds_no_caveat() {
        assert!(budget_refusal(false, true).ends_with("to free reserves."));
    }

    /// The exit is whichever side pays the allocated asset back in: the buy for
    /// a BTC-denominated workspace, the sell for a USD one.
    #[test]
    fn the_order_that_recovers_the_allocated_asset_is_the_one_exempted() {
        let usd = gate("USD", dec!(50));
        assert!(!is_over_allocated(usd.screen(limit(
            OrderSide::Sell,
            "BTC/USD",
            dec!(1)
        ))));
        assert!(is_over_allocated(usd.screen(limit(
            OrderSide::Buy,
            "BTC/USD",
            dec!(1)
        ))));

        let btc = gate("BTC", dec!(50));
        assert!(!is_over_allocated(btc.screen(limit(
            OrderSide::Buy,
            "BTC/USD",
            dec!(1)
        ))));
        assert!(is_over_allocated(btc.screen(limit(
            OrderSide::Sell,
            "BTC/USD",
            dec!(1)
        ))));
    }

    /// A pair carrying the allocated asset on neither leg cannot reduce the
    /// shortfall, so it is treated as spending rather than as an exit.
    #[test]
    fn a_pair_that_cannot_reduce_the_shortfall_is_not_an_exit() {
        let usd = gate("USD", dec!(50));
        for side in [OrderSide::Buy, OrderSide::Sell] {
            assert!(
                is_over_allocated(usd.screen(limit(side, "ETH/BTC", dec!(1)))),
                "{side} ETH/BTC does not pay USD back in"
            );
        }
    }

    /// The venue spells pairs several ways; the exemption cannot depend on
    /// which.
    #[test]
    fn the_exemption_survives_the_venues_pair_spellings() {
        let usd = gate("USD", dec!(50));
        for pair in ["BTC/USD", "XBTUSD", "XXBTZUSD", "btcusd"] {
            assert!(
                !is_over_allocated(usd.screen(limit(OrderSide::Sell, pair, dec!(1)))),
                "selling {pair} recovers USD"
            );
        }
    }

    /// An absurd order must fail closed as a refusal, never a panic.
    #[test]
    fn an_absurd_volume_is_a_refusal_not_a_panic() {
        let refused =
            gate("USD", dec!(1000)).screen(limit(OrderSide::Buy, "BTC/USD", Decimal::MAX));
        assert!(matches!(refused, Err(Refusal::Money(_))));
    }

    fn mirrored(
        txid: &str,
        side: OrderSide,
        order_type: PaperOrderType,
        volume: Decimal,
    ) -> PaperOrder {
        let valuation = match order_type {
            PaperOrderType::Limit => Some(dec!(64000)),
            PaperOrderType::Market => None,
        };
        PaperOrder::observed(
            OrderId::from(txid),
            side,
            &"BTC/USD".parse().unwrap(),
            order_type,
            volume,
            valuation,
            chrono::DateTime::UNIX_EPOCH,
        )
    }

    fn working(volume_executed: Decimal) -> VenueOrder {
        VenueOrder {
            progress: OrderProgress::Working,
            volume_executed,
            cost: Decimal::ZERO,
            fee: Decimal::ZERO,
            price: Decimal::ZERO,
        }
    }

    /// An unanswered limit sell can bring in its volume at its price, a market
    /// sell an unknown amount, counted as none.
    #[test]
    fn an_unanswered_sell_can_bring_in_its_volume_at_its_own_price() {
        let open = [
            mirrored(
                "OTXID-000000-0001",
                OrderSide::Sell,
                PaperOrderType::Limit,
                dec!(0.25),
            ),
            mirrored(
                "OTXID-000000-0002",
                OrderSide::Sell,
                PaperOrderType::Market,
                dec!(1),
            ),
        ];
        let mut unfolded = UnfoldedFills::default();
        open.iter()
            .for_each(|order| unfolded.record_unanswered(order));
        assert_eq!(unfolded.of("USD", &open), dec!(16000));
        assert_eq!(unfolded.of("BTC", &open), Decimal::ZERO);
    }

    /// Regression: one unanswered buy made every open buy count its whole
    /// volume, so a 10 BTC buy with nothing filled let an exit sell 10 BTC.
    #[test]
    fn each_open_order_counts_by_what_the_venue_said_of_it() {
        let answered = mirrored(
            "OANSWR-00001-AAAAAA",
            OrderSide::Buy,
            PaperOrderType::Limit,
            dec!(10),
        );
        let unanswered = mirrored(
            "OSILNT-00001-AAAAAA",
            OrderSide::Buy,
            PaperOrderType::Limit,
            dec!(0.001),
        );
        let placed_since = mirrored(
            "OLATER-00001-AAAAAA",
            OrderSide::Buy,
            PaperOrderType::Limit,
            dec!(5),
        );
        let mut unfolded = UnfoldedFills::default();
        unfolded.record(&answered, &working(dec!(0)));
        unfolded.record_unanswered(&unanswered);
        assert_eq!(
            unfolded.of("BTC", &[answered, unanswered, placed_since]),
            dec!(0.001)
        );
    }
}
