# Paper trading

Paper trading tests trading logic against live Kraken prices with simulated
money. Spot and Futures each have their own paper engine. Both can run without a
Kraken account when using local fees.

## Spot paper trading

There are two ways to place a spot paper order:

- `kraken paper buy` and `kraken paper sell` always simulate.
- Inside a paper workspace (`KRAKEN_WORKSPACE` or `--workspace`), the live verbs
  `kraken order buy`, `balance`, `open-orders` and `trades-history` act on the
  simulated account too. A strategy that sticks to these verbs, with `--type`
  and `--price`, runs unchanged once you promote it to live (see
  [Strategy workspaces](workspaces.md#strategy-workspaces)). Inside a workspace,
  `order buy` and `sell` refuse `--cl-ord-id`, `--oflags` and most other
  advanced flags.

An exported `KRAKEN_WORKSPACE` lasts only as long as its shell. A new terminal
does not have it, and an agent's next shell call may not either, so
`kraken order buy` there is a real order. `--workspace <name>` on the command
does not depend on the shell.

`paper buy` defaults to a market order and `order buy` to a limit order, so pass
`--type` when you switch. Paper supports `market` and `limit` orders, a
configurable flat slippage model, and no partial fills.

To test at the account’s current Spot fees, add `--fee-rates-from BTC/USD` to
`workspace create` or `workspace reset` (also `paper init` or `paper reset`).
This signs a `TradeVolume` read with Spot Query Funds credentials and stores the
maker and taker rates in the paper workspace. To set both rates offline, pass
`--fee-rate` with the fraction you want to simulate, or supply both
`--maker-fee-rate` and `--taker-fee-rate`. Reset keeps stored rates unless you
change them.

**Agent pattern:**

```bash
kraken workspace create sandbox --capital 10000 --mode paper --fee-rate "$PAPER_FEE_RATE" -o json && {
  export KRAKEN_WORKSPACE=sandbox
  kraken paper buy BTCUSD 0.01 -o json
  kraken paper sell BTCUSD 0.005 --type limit --price 90000 -o json
  kraken workspace status -o json
  kraken workspace reset --yes -o json   # dangerous: only when your human asks for a reset
  unset KRAKEN_WORKSPACE
}
```

**Human pattern:**

```bash
kraken workspace create sandbox-eur --capital 5000 --currency EUR --mode paper --fee-rate "$PAPER_FEE_RATE" && {
  export KRAKEN_WORKSPACE=sandbox-eur
  kraken paper buy BTCEUR 0.01
  kraken paper balance
  kraken paper status
  kraken paper orders
  kraken paper history
  kraken workspace reset
  unset KRAKEN_WORKSPACE
}
```

| Command                                                                                                                                                          | Description                                                                                                                                  |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `kraken paper init [NAME] [--capital 10000] [--currency USD] [--fee-rates-from PAIR] [--fee-rate R] [--maker-fee-rate R --taker-fee-rate R] [--slippage-rate 0]` | Older shortcut for `workspace create --mode paper`. With no workspace selected it creates one named `global`                                 |
| `kraken paper reset [NAME] [--capital N] [--currency C] [--fee-rates-from PAIR] [--maker-fee-rate R] [--taker-fee-rate R] [--slippage-rate S] [--yes]`           | Shortcut for `workspace reset`: starts a new capital epoch. Open orders are dropped unfilled; `paper orders` and `paper history` start empty |
| `kraken paper balance [NAME] [--hide-zero]`                                                                                                                      | All balances (total, reserved, available)                                                                                                    |
| `kraken paper buy <PAIR> <VOL> [--type limit --price P]`                                                                                                         | Paper buy (market or limit)                                                                                                                  |
| `kraken paper sell <PAIR> <VOL> [--type limit --price P]`                                                                                                        | Paper sell (market or limit)                                                                                                                 |
| `kraken paper orders`                                                                                                                                            | Open limit orders                                                                                                                            |
| `kraken paper cancel <ORDER_ID>`                                                                                                                                 | Cancel a limit order                                                                                                                         |
| `kraken paper cancel-all`                                                                                                                                        | Cancel all limit orders                                                                                                                      |
| `kraken paper history`                                                                                                                                           | Filled trade history                                                                                                                         |
| `kraken paper status`                                                                                                                                            | Portfolio value, unrealized P&L, trade count                                                                                                 |

Prices come from the public Kraken Ticker API (no auth needed). A resting limit
order pays the chosen maker rate when it fills. A market order or a limit order
that crosses the book when placed pays the chosen taker rate. Optional slippage
simulation applies a flat rate to taker fills: buys fill at
`ask * (1 + slippage_rate)`, sells at `bid * (1 - slippage_rate)`. Default
slippage is 0.0 (no simulation). A limit order that the market already crosses
when placed fills at once at that market-order price, but never past its limit.
Otherwise it rests: the next `paper buy`, `sell`, `orders`, `cancel`,
`cancel-all`, `history` or `status` checks it against the live price, and once
the market has crossed the limit it fills at the limit price, not at the better
market price.

In table mode, `paper buy`, `sell`, `cancel`, `cancel-all` and `status` lead
with a `[PAPER] Simulated Trading` row, and `paper orders` and `history` put
`[PAPER]` in their first column header. Their JSON carries `"mode": "paper"`, as
does the JSON of `paper balance` and `paper init`. `paper init` shows a plain
`Mode` row; the `paper balance` table and all `paper reset` output carry no
marker.

## Futures paper trading

Near-parity with live `kraken futures order` commands. Supports all 8 order
types (market, limit, post, stop, take-profit, ioc, trailing-stop, fok),
leverage and margin tracking, position aggregation/netting, liquidation
simulation, and funding rate accrual. `--type` defaults to `limit`. Choose the
fee fraction at initialization with `--fee-rate`. Known differences:
`order-status` accepts a single ID (live accepts multiple), a resting limit or
post-only fills as soon as the market reaches its price, with no maker queue
priority, and fills use the bid/ask snapshot with no depth-based slippage. An
IOC or FOK fills at the best bid/ask but never past its limit. A post-only is
refused at or through the last trade (else the mark) as well as the touch, even
where live Kraken would rest it, because paper would fill it there at once;
`edit-order` changing its price checks the same. An order that adds to an open
position is margined at that position's leverage, which the order's `--leverage`
and a later `set-leverage` do not change; a resting add-on holds margin at the
lower of the two leverages until it fills, in case the position closes first.
Only IOC and reduce-only orders fill in part: an IOC takes the book depth
available at the limit price and cancels the rest, and a reduce-only order fills
at most the position left.

The live commands differ in more than the prefix. `futures paper buy`/`sell`
become `futures order buy`/`sell`, which take no `--leverage` (set it with
`futures set-leverage`), and `futures paper orders` becomes
`futures open-orders`. `edit-order`, `cancel`, `cancel-all`, `batch-order`,
`order-status`, `positions`, `fills`, `leverage` and `set-leverage` keep their
names under `futures`. `init`, `reset`, `balance` and `status` are paper-only;
`futures accounts` shows the live wallet. Live `futures history` is public trade
history; your own past orders and fills are in `futures history-orders` and
`futures history-executions`.

Futures paper state is global, not per workspace. Run it with no workspace
selected (`unset KRAKEN_WORKSPACE` if an earlier example exported it): inside a
workspace only `balance`, `status`, `orders`, `order-status`, `positions`,
`fills`, `history` and `leverage` run; every mutation is refused.

Set `FUTURES_PAPER_FEE_RATE` to the Futures fee fraction you want to simulate.
Successful JSON responses include `"mode": "futures_paper"`. Most table views
are labeled `[FUTURES PAPER]` or `[FP]`.

**Agent pattern:**

```bash
kraken futures paper init --fee-rate "$FUTURES_PAPER_FEE_RATE" --balance 10000 -o json && {
  kraken futures paper buy PF_XBTUSD 1 --leverage 10 --type market -o json
  kraken futures paper sell PF_ETHUSD 5 --leverage 20 --type market -o json
  kraken futures paper positions -o json
  kraken futures paper status -o json
  kraken futures paper reset -o json
}
```

**Human pattern:**

```bash
kraken futures paper init --fee-rate "$FUTURES_PAPER_FEE_RATE" --balance 10000 --currency USD && {
  kraken futures paper buy PF_XBTUSD 1 --leverage 10 --type market
  kraken futures paper sell PF_XBTUSD 1 --leverage 10 --type limit --price 70000
  kraken futures paper positions
  kraken futures paper balance
  kraken futures paper fills
  kraken futures paper history
  kraken futures paper reset
}
```

| Command                                                                                    | Description                                                    |
| ------------------------------------------------------------------------------------------ | -------------------------------------------------------------- |
| `kraken futures paper init --fee-rate R [--balance B] [--currency C]`                      | Initialize futures paper account                               |
| `kraken futures paper reset [--balance B] [--currency C] [--fee-rate R]`                   | Reset account (clear positions, orders, fills)                 |
| `kraken futures paper balance`                                                             | Collateral, used margin, available margin, unrealized P&L      |
| `kraken futures paper status`                                                              | Equity, P&L since start, unrealized P&L, position/order counts |
| `kraken futures paper buy <SYM> <SIZE> [--leverage L] [--type TYPE] ...`                   | Paper long (all 8 order types)                                 |
| `kraken futures paper sell <SYM> <SIZE> [--leverage L] [--type TYPE] ...`                  | Paper short (all 8 order types)                                |
| `kraken futures paper orders`                                                              | Open resting orders                                            |
| `kraken futures paper order-status <ID>`                                                   | Query specific order                                           |
| `kraken futures paper edit-order --order-id <ID> [--size S] [--price P] [--stop-price SP]` | Edit a resting order                                           |
| `kraken futures paper cancel --order-id <ID>`                                              | Cancel order (also supports `--cli-ord-id`)                    |
| `kraken futures paper cancel-all [--symbol SYM]`                                           | Cancel all (optional symbol filter)                            |
| `kraken futures paper batch-order '<JSON>'`                                                | Batch order placement                                          |
| `kraken futures paper positions`                                                           | Open positions with mark price, liquidation, P&L               |
| `kraken futures paper fills`                                                               | Fill history                                                   |
| `kraken futures paper history`                                                             | Closed positions and cancelled orders                          |
| `kraken futures paper leverage [--symbol SYM]`                                             | Current leverage preferences                                   |
| `kraken futures paper set-leverage <SYM> <LEV>`                                            | Set default leverage per symbol                                |

`futures paper buy` and `sell` also take `--stop-price`,
`--trigger-signal mark|index|last`, `--client-order-id`, `--reduce-only`,
`--trailing-stop-max-deviation` and
`--trailing-stop-deviation-unit percent|quote_currency`, the same as the live
order commands. A trailing stop takes neither `--price` nor `--stop-price`, as
live; it trails the `--trigger-signal` price, and paper defaults its unit to
percent. A percent deviation must be from 0.1 to 50, live and paper.

Prices come from the public Kraken Futures Ticker API (no auth needed). Taker
fees are simulated. Positions track leverage, margin, and liquidation prices.
Funding rates are accrued based on the public funding rate API. Spot paper and
futures paper are fully independent: resetting one does not affect the other.
