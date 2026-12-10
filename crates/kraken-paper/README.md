# kraken-paper

The paper-trading engines on one shared core: `spot`, an event-sourced cash
account, and `futures`, a margin account with leveraged positions, liquidation
and funding.

## Purpose

Owns the money rules of paper trading: order validation, fills, fees, margin and
exact-`Decimal` valuation, plus where each account's state is kept. It defends
one boundary: CLI flags, config directories, sessions and the venue client all
stay above it.

## Architecture

Ports & Adapters. Each engine decides on prices passed in as arguments, never
fetched, and where its state lives on disk is the caller's choice. Each engine
has one facade, shaped like kraken-api-sdk's `Client`: `trade()` changes the
account, `account()` reads it, and every call takes `&self`. The facade reads
prices through the one port its host implements.

**The shared core** (`src/shared/`, re-exported at the crate root) is the
vocabulary both engines are built from:

- `Quote` (ask and bid) with the one crossing rule a resting order fills on
- `OrderId`, `FillId` and `EventId`, minted from one counter per account
- `Rate`, a fee or slippage rate in `[0, 1]`, with `fee_on(notional)`
- `Pnl`, the change from a starting balance, in amount and percent
- `validate_money` and `MoneyError`, the overflow guard on every input (the
  `MAX_MONEY` cap itself is crate-private)
- `Error<P, E>`, a facade failure: the engine refused (`Paper`) or the host's
  port failed (`Venue`)

**spot** sits behind `SpotPaper`, over a `Journal` (the event log's path and who
writes it) and the `SpotQuotes` port.

- `trade()` places, validates and cancels. An `OrderRequest` carries an
  `OrderKind`, so a limit order always has its price.
- `account()` reads open orders, history and a valued `Status`.
- Each verb holds the journal's writer lock for its whole read, decide and
  append. It first settles resting orders against the quotes (best-effort, so an
  offline machine can still read) and leaves its outcome on the audit trail;
  `Journal::record_failure` records a failed command.
- Beneath the facade the engine is a fold. `decide_*` validates and computes the
  event that would record a request, without mutating and without reading a
  clock. `apply` folds recorded events back into `PaperState`, so a replayed
  journal always reproduces the live account. `PaperState` is read through
  accessors only.
- `PaperAccount` is the locked journal: `settle` fills crossed orders at a given
  instant, and `fund`, `reset` and `promote` write an account's epochs.
- `FeeRates` is an epoch's maker and taker rate: a resting limit order pays
  maker, a market order or a limit that crosses the book when placed pays taker.
  It reads a 0.5.x journal's one `fee_rate` as both.

A host implements `SpotQuotes::quote` over its client and gets the crate's
policy for the rest: batched quotes, the best-effort settle, and a valuation
that falls back to asset-by-asset marks and inverts a market listed the other
way round. A recorded tape implements the port too
(`kraken_replay::ReplayQuotes`), overriding `settle` and `value` because its
marks come from folding the tape.

**futures** sits behind `FuturesPaper`, priced through `MarketFeed`. `trade()`
places, amends and cancels; `account()` reads, with each read model's
`Freshness` saying when it was last fully priced and what it could not price.
Each call holds the state file's lock for its whole read-modify-write, and the
market-priced calls reconcile first, best-effort. `StateFile` owns the account's
lifecycle (`init`, `reset`) and still reads the 0.4 and 0.5 layouts.

Layout:

- `shared/`: the core above
- `spot/client.rs`: the `SpotPaper` facade, its namespaces, `Journal`, the
  request and read models
- `spot/engine.rs`: `PaperState` and its rules
- `spot/records.rs`: the journal's wire vocabulary (events, orders, trades)
- `spot/valuation.rs`, `spot/quotes.rs`: marking an account, and the
  `SpotQuotes` port with its settle and valuation policy
- `spot/account.rs`: the journal-backed store
- `futures/client.rs`: the `FuturesPaper` facade; `trade/` and `account/` hold
  its namespaces, requests and read models
- `futures/market.rs`: the `MarketFeed` port; `futures/store.rs`: the state file
- `futures/engine/`: the crate-private `MarginAccount` and its rules (margin,
  placement, netting, amend, reconcile, pricing)

## Interface

What crosses upward:

- the shared core, as listed above, and `OrderSide`
- under `spot`: `SpotPaper` with `TradeNamespace` and `AccountNamespace`,
  `Journal`, `SpotQuotes` and `Quotes`, `OrderRequest`, `OrderKind`,
  `Placement`, `History`, `Status`, `Valuation`, `SpotError` and `Error`; the
  engine's `PaperState` and the journal records (`AccountEvent`, `PaperConfig`,
  `PaperOrder`, `PaperTrade`, `PaperOrderType`, `CommandEntry`,
  `VenueSnapshot`); `account::{PaperAccount, AccountRecord, Origin}`; the fee
  rates `FeeRates` chosen when funding an account (`FeeRates::DEFAULT` holds
  historical terms for replay), `DEFAULT_SLIPPAGE_RATE` and `BALANCE_DUST`
- under `futures`: `FuturesPaper`, `StateFile`, `MarketFeed` with the `Ticker`
  and `OrderBook` it returns, the requests in `trade`, the records (`Order`,
  `Position`, `Fill`, `HistoryEvent`), the read models in `account` (`Balance`,
  `Status`, `Positions`, `Freshness`), `FuturesError` and `Error`

What never enters: clap, config-dir resolution, session naming, a runtime, a
venue client.

## Errors

Each engine has one error enum with a variant per refusal. The binary bridges
both to the JSON envelope in one place, `kraken-app/src/errors.rs`. Futures
refusals are worded without CLI flags and the bridge adds the recovery hints;
spot refusals keep their 0.5 texts, hints included, because the lab and the
workspace print them without the bridge.

- `SpotError`: money and symbol refusals, `CashShort` and `BalanceShort`,
  `OrderNotFound`, `NotInitialized`, `AlreadyInitialized`, `NewerJournal` (a
  journal from a newer build; `config`) and `Journal` (storage, transparent over
  `kraken_recording::Error`).
- `UnknownOrderType`: an order type the spot engine does not trade.
- `FuturesError`: the futures refusals, plus `Unreadable` and `UnknownFormat`
  for a state file this build cannot read (`StateFile::reset` recovers both),
  `Store` and `Io`.
- `Error<P, E>`: a facade verb's failure. `Venue` carries the host port's own
  error untouched.

## Testing

Exact-`Decimal` tests for every fee, fill, margin and valuation rule.
`tests/account_lifecycle.rs` drives the spot journal through the public API
only, and `tests/journal_wire.rs` pins a journal written by 0.5.1: it must read
back unchanged and fold. `spot/facade_tests.rs` and `futures/tests.rs` drive
each facade end to end against a fake port and a temp journal or state file.

```text
cargo test -p kraken-paper
```
