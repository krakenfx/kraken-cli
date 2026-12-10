---
name: kraken-twap-execution
version: 1.0.0
description: "Execute large orders as time-weighted slices to reduce market impact."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
    skills: ["kraken-spot-execution"]
---

# kraken-twap-execution

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill for:
- breaking a large order into smaller time-spaced slices
- reducing market impact and slippage on size
- executing over minutes, hours, or days
- tracking average fill price across slices

## Core Concept

Time-Weighted Average Price (TWAP) splits a large order into N equal slices executed at regular intervals. The goal is to achieve an average price close to the time-weighted market average, reducing the impact a single large order would have on the book.

## Parameters

- **Total volume**: the full amount to buy or sell
- **Slices**: number of child orders (e.g., 10)
- **Interval**: time between slices (e.g., 60s, 300s)
- **Slice volume**: total volume / slices

## Paper TWAP Test

Create `sandbox` once in a separate Bash call. Stop if setup fails. Skip setup on later runs in this workspace.

```bash
set -e
kraken workspace create sandbox --capital 50000 --mode paper \
  --fee-rate "${PAPER_FEE_RATE:?Set PAPER_FEE_RATE to your chosen fee fraction}" -o json
```

After setup succeeds, run the TWAP block.

```bash
(
  set -euo pipefail
  # This paper check skips the delay between slices.
  kraken --workspace sandbox paper buy BTCUSD 0.01 -o json
  kraken --workspace sandbox paper buy BTCUSD 0.01 -o json
  kraken --workspace sandbox paper buy BTCUSD 0.01 -o json

  kraken --workspace sandbox paper history -o json
  kraken workspace status sandbox -o json
)
```

Repeat the TWAP block for another set of slices in the same paper workspace.

## Live TWAP Loop

The agent runs this loop externally (the CLI does not have a built-in scheduler).
As written, the loop sends every slice without asking anyone, so run it only at
autonomy level 4+. Below that, run one validated slice per approved call and wait
the interval between calls.
Live orders run outside the paper workspace, so clear it first:

```bash
unset KRAKEN_WORKSPACE
TOTAL_VOLUME=0.05
SLICES=5
# bc prints .01000000; printf adds the leading zero an amount needs.
SLICE_VOL=$(LC_ALL=C printf '%.8f' "$(echo "scale=8; $TOTAL_VOLUME / $SLICES" | bc)")
INTERVAL=60

RUN=$(date +%s)
for i in $(seq 1 $SLICES); do
  kraken order buy BTCUSD $SLICE_VOL --type market --cl-ord-id "twap-$RUN-$i" --validate -o json 2>/dev/null || break
  # A failure prints its envelope here; on "verify_first": true, follow kraken-error-recovery before any retry.
  kraken order buy BTCUSD $SLICE_VOL --type market --cl-ord-id "twap-$RUN-$i" -o json 2>/dev/null || break
  [ $i -lt $SLICES ] && sleep $INTERVAL
done
```

## Limit-Order TWAP Variant

Use limit orders at the current best bid/ask for potentially better fills:

```bash
PRICE=$(kraken ticker BTCUSD -o json 2>/dev/null | jq -r '.[].ask_price')
kraken order buy BTCUSD $SLICE_VOL --type limit --price $PRICE -o json 2>/dev/null
```

Check fill status before the next slice. Cancel unfilled orders and adjust:

```bash
kraken open-orders -o json 2>/dev/null
```

## Tracking Average Fill

After all slices, compute the volume-weighted average price from trade history:

```bash
kraken trades-history --consolidate-taker -o json 2>/dev/null
```

Sum (price * volume) for each fill, divide by total volume filled.

## Rate Limit Awareness

The CLI does not pre-throttle requests. On a `rate_limit` error, pause the loop. If `verify_first` is true, check whether that slice executed before resuming. Otherwise, follow `suggestion` to adjust the interval. A 60-second interval between slices is well within budget for all tiers. For shorter intervals, consult the `kraken-rate-limits` skill for per-tier counter costs and decay rates.

## Hard Rules

- Each live slice requires human approval unless operating at autonomy level 4+.
- Track cumulative fill volume and stop if total exceeds target (handle partial fills).
- On error, pause the loop rather than skipping the slice; resume after recovery.
- Log every slice for post-execution analysis.
- If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
