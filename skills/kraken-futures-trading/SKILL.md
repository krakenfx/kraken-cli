---
name: kraken-futures-trading
version: 1.0.0
description: "Place, manage, and monitor futures orders across the full lifecycle."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
---

# kraken-futures-trading

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill for:
- placing futures buy and sell orders (market, limit, post, stop, take-profit, ioc, trailing-stop, fok)
- editing and cancelling futures orders
- batch order placement for multi-leg strategies
- monitoring open positions and fills

## Authentication

Futures use separate credentials from spot:

```bash
export KRAKEN_FUTURES_API_KEY="your-futures-key"
export KRAKEN_FUTURES_API_SECRET="your-futures-secret"
```

## Safe Execution Flow

1. Check available contracts:
   ```bash
   kraken futures instruments -o json 2>/dev/null
   ```
2. Read current price:
   ```bash
   kraken futures ticker PF_XBTUSD -o json 2>/dev/null
   ```
3. Check account state:
   ```bash
   kraken futures accounts -o json 2>/dev/null
   ```
4. Place order (requires human approval):
   ```bash
   kraken futures order buy PF_XBTUSD 1 --type limit --price 50000 -o json 2>/dev/null
   ```
5. Verify placement:
   ```bash
   kraken futures open-orders -o json 2>/dev/null
   ```

## Order Types

Market order:

```bash
kraken futures order buy PF_XBTUSD 1 --type market -o json 2>/dev/null
```

Limit order:

```bash
kraken futures order sell PF_XBTUSD 1 --type limit --price 70000 -o json 2>/dev/null
```

Stop order:

```bash
kraken futures order buy PF_XBTUSD 1 --type stop --stop-price 55000 --trigger-signal mark -o json 2>/dev/null
```

Trailing stop:

```bash
kraken futures order sell PF_XBTUSD 1 --type trailing-stop --trailing-stop-max-deviation 500 --trailing-stop-deviation-unit quote_currency --trigger-signal mark -o json 2>/dev/null
```

Reduce-only (close position without opening new exposure):

```bash
kraken futures order sell PF_XBTUSD 1 --type market --reduce-only -o json 2>/dev/null
```

## Batch Orders

Place multiple orders atomically (useful for bracket entries):

```bash
kraken futures batch-order '{"batchOrder":[
  {"order":"send","order_tag":"entry","symbol":"PF_XBTUSD","side":"buy","size":1,"orderType":"lmt","limitPrice":50000},
  {"order":"send","order_tag":"tp","symbol":"PF_XBTUSD","side":"sell","size":1,"orderType":"lmt","limitPrice":55000,"reduceOnly":true}
]}' -o json 2>/dev/null
```

Each instruction is `send`, `edit` or `cancel`. Pass a file as `@orders.json`.
`kraken futures paper batch-order` takes a bare array of rows named like the
paper flags instead: `[{"symbol":"PF_XBTUSD","side":"buy","size":1,"type":"limit","price":50000}]`.
It refuses a field it does not know, so spell them as the flags do
(`stop_price`, `reduce_only`).

## Edit and Cancel

Edit in place:

```bash
kraken futures edit-order --order-id <ID> --price 51000 -o json 2>/dev/null
```

Cancel one:

```bash
kraken futures cancel --order-id <ID> -o json 2>/dev/null
```

Cancel all. `--yes` skips the CLI prompt, so pass it only after the user approves:

```bash
kraken futures cancel-all --yes -o json 2>/dev/null
```

Cancel by symbol:

```bash
kraken futures cancel-all --symbol PF_XBTUSD --yes -o json 2>/dev/null
```

## Position Monitoring

Open positions:

```bash
kraken futures positions -o json 2>/dev/null
```

Recent fills:

```bash
kraken futures fills --since 2024-01-01T00:00:00Z -o json 2>/dev/null
```

Execution history:

```bash
kraken futures history-executions --since 2024-01-01T00:00:00Z --sort desc -o json 2>/dev/null
```

Order history:

```bash
kraken futures history-orders --sort desc -o json 2>/dev/null
```

## Dead Man's Switch

Enable for unattended sessions. All orders cancel if the timer expires:

```bash
kraken futures cancel-after 600 -o json 2>/dev/null
```

Refresh periodically. If the agent crashes, orders auto-cancel.

## Paper Trading

Test futures strategies without real money using `kraken futures paper`. Near-parity with live futures: all 8 order types (market, limit, post, stop, take-profit, ioc, trailing-stop, fok); leverage, margin tracking, liquidation simulation, and funding rates. Known differences: single-ID `order-status`; a resting limit or post-only fills as soon as the market reaches its price, with no maker queue priority; fills use the bid/ask snapshot with no depth-based slippage; an IOC or FOK fills at the best bid/ask but never past its limit; a post-only is refused at or through the last trade (else the mark) as well as the touch, even where live Kraken would rest it, because paper would fill it there at once, and `edit-order` changing its price checks the same; an order that adds to an open position is margined at that position's leverage, which the order's `--leverage` and a later `set-leverage` do not change, and a resting add-on holds margin at the lower of the two leverages until it fills, in case the position closes first. Only IOC and reduce-only orders fill partially: an IOC fills the size the book snapshot holds at or better than its limit and cancels the rest, and a reduce-only order fills at most the position left.

Set `FUTURES_PAPER_FEE_RATE` to the Futures fee fraction to simulate.

```bash
(
  set -euo pipefail
  unset KRAKEN_WORKSPACE
  kraken futures paper init --balance 10000 \
    --fee-rate "${FUTURES_PAPER_FEE_RATE:?Set FUTURES_PAPER_FEE_RATE to the Futures fee fraction to simulate}" -o json
  kraken futures paper buy PF_XBTUSD 1 --leverage 10 --type market -o json
  kraken futures paper positions -o json
  kraken futures paper status -o json
  kraken futures paper reset -o json
)
```

To go live, `futures paper buy` and `sell` become `futures order buy` and `sell` without `--leverage` (set it first with `kraken futures set-leverage`), and the reads become `kraken futures positions`, `kraken futures open-orders` and `kraken futures fills`. `kraken-paper-to-live` has the full mapping. No credentials required for paper trading.

Paper trailing stops take the live inputs: `--trailing-stop-max-deviation`, `--trailing-stop-deviation-unit` and `--trigger-signal`. Like live, they refuse `--price` and `--stop-price`, and `edit-order` cannot move their stop. The anchor starts at the trigger-signal price, and `stop_price` in `orders` is the price the stop fires at, updated as the anchor trails. Paper defaults the unit to percent; live requires it. Both refuse a percent deviation outside 0.1 to 50.

## Hard Rules

- Never place, edit or cancel futures orders without explicit human approval. Futures order commands have no `--validate` dry run; rehearse on `kraken futures paper`.
- Always check `futures accounts` before trading to confirm margin availability.
- Use `--reduce-only` when closing positions to prevent accidental flips.
- Enable `cancel-after` for any automated session.
- Test strategies with `kraken futures paper` before going live.
- If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
