---
name: kraken-dca-strategy
version: 1.0.0
description: "Dollar cost averaging with scheduled buys and performance tracking."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
---

# kraken-dca-strategy

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill for:
- implementing a recurring buy strategy at fixed intervals
- tracking average cost basis over time
- comparing DCA performance against lump-sum entry
- running DCA simulations in paper mode first

## Core Concept

Dollar cost averaging buys a fixed dollar amount of an asset at regular intervals regardless of price. This reduces timing risk and smooths entry cost over volatile periods.

## Paper DCA Loop (Test First)

Always validate the strategy in paper mode before going live.

Set `PAPER_FEE_RATE` to your chosen fee as a decimal fraction and start with a new paper workspace named `sandbox`. Each interval quotes a $100 buy using that workspace's fees. The fill price can change after the quote.

```bash
(
  set -euo pipefail
  kraken workspace create sandbox --capital 10000 --mode paper --currency USD \
    --fee-rate "${PAPER_FEE_RATE:?Set PAPER_FEE_RATE to your chosen fee fraction}" -o json

  for interval in 1 2; do
    volume=$(kraken --workspace sandbox fees BTCUSD --spend 100 -o json | jq -er '.volume')
    kraken --workspace sandbox paper buy BTCUSD "$volume" -o json
    kraken workspace status sandbox -o json
  done
  kraken --workspace sandbox paper history -o json
)
```

## Live DCA Single Buy

Live orders run outside the paper workspace, so run `unset KRAKEN_WORKSPACE`
first. Inside it, the buy fills on paper and `trades-history --consolidate-taker`
is refused.

Read the account's taker rate, in percent, before each interval's buy: it holds until the fee tier or a fee promotion changes, and promotions are not reported. Stop if `TAKER_PCT` is empty: the pair has no fee entry.

```bash
TAKER_PCT=$(kraken fees BTCUSD -o json 2>/dev/null | jq -r '.pairs[0].taker_pct // empty')
```

Each interval, the agent executes one market buy for the fixed amount:

1. Read the price and size the buy so that cost plus fee is about the amount (e.g., $100):
   ```bash
   PRICE=$(kraken ticker BTCUSD -o json 2>/dev/null | jq -r '.[].ask_price')
   VOLUME=$(LC_ALL=C printf '%.8f' "$(echo "scale=8; 100 / ($PRICE * (1 + $TAKER_PCT / 100))" | bc)")
   ```
   The amount holds at this ask. A market order can fill higher; the limit variant below caps the cost.
2. Validate the order:
   ```bash
   kraken order buy BTCUSD $VOLUME --type market --validate -o json 2>/dev/null
   ```
3. Execute (requires human approval):
   ```bash
   kraken order buy BTCUSD $VOLUME --type market -o json 2>/dev/null
   ```
4. Log the trade for cost basis tracking.

## Cost Basis Tracking

After each buy, query trade history to compute running average:

```bash
kraken trades-history --consolidate-taker -o json 2>/dev/null
```

The agent should maintain a running total:
- Total invested (sum of each trade's `cost` plus its `fee`)
- Total units acquired (sum of all volumes)
- Average cost = total invested / total units
- Current value = total units * current price
- Unrealized P&L = current value - total invested

## Limit-Order DCA Variant

Instead of market buys, place limit orders slightly below the current price for better fills:

```bash
PRICE=$(kraken ticker BTCUSD -o json 2>/dev/null | jq -r '.[].bid_price')
LIMIT=$(LC_ALL=C printf '%.2f' "$(echo "scale=2; $PRICE * 0.998" | bc)")
# Size with TAKER_PCT from above: a resting order pays the lower maker rate, so
# the total stays within budget either way.
VOLUME=$(LC_ALL=C printf '%.8f' "$(echo "scale=8; 100 / ($LIMIT * (1 + $TAKER_PCT / 100))" | bc)")
kraken order buy BTCUSD $VOLUME --type limit --price $LIMIT -o json 2>/dev/null
```

Check fill status at the next interval. Cancel unfilled orders before placing new ones:

```bash
kraken open-orders -o json 2>/dev/null
kraken order cancel <UNFILLED_TXID> -o json 2>/dev/null
```

## Multi-Asset DCA

Split a fixed budget across multiple assets (e.g., 60% BTC, 30% ETH, 10% SOL):

```bash
# $100 total: $60 BTC, $30 ETH, $10 SOL
# One call reads every rate, each pair under the name you gave:
kraken fees BTCUSD ETHUSD SOLUSD -o json 2>/dev/null
# One call prices all three:
kraken ticker BTCUSD ETHUSD SOLUSD -o json 2>/dev/null
# Size each buy with its own rate and ask, then place orders sequentially
```

## Scheduling

The CLI does not include a built-in scheduler. Agents should use external scheduling (cron, task scheduler, or the agent's own loop timer) to trigger DCA buys at the chosen interval (daily, weekly, bi-weekly, monthly).

## Hard Rules

- Never execute live DCA buys without explicit human approval for the strategy and per-trade confirmation (unless operating at autonomy level 4+).
- Always paper-test the DCA loop first.
- Track cost basis after every buy; do not lose history.
- Cancel stale limit orders before placing new ones to avoid duplicate exposure.
- If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
