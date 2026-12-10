---
name: kraken-paper-strategy
version: 1.0.0
description: "Test strategy logic on paper trading before touching live funds."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
---

# kraken-paper-strategy

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill for:
- validating entry and exit logic on spot markets
- testing position sizing and simple rebalance loops
- rehearsing error handling without risk

For futures paper trading (leverage, margin, shorts, liquidation), see `kraken futures paper` commands. This skill covers spot paper trading only.

## Limitations

Paper trading runs locally against live market prices. It simulates fees and slippage but has other limitations.

- **Choose fees at creation.** Paper charges the maker rate on a resting limit order and the taker rate on a market order or a limit that crosses the book when placed. Copy the account's current pair rates once with `--fee-rates-from BTC/USD` (requires Spot Query Funds credentials), or set them with `--maker-fee-rate` and `--taker-fee-rate` (or one `--fee-rate` for both) at `workspace create`; `workspace reset` can change them. A limit buy the book crosses when placed fills as taker, so it needs funds for the taker fill, not only the maker hold; with less it is refused, not rested. Live fees depend on the account's tier and the pair; read them with `kraken fees <PAIR> -o json`.
- **Slippage is configurable.** A flat slippage rate can be applied to taker fills (market orders and limit orders that the market already crosses) with `--slippage-rate` (default: 0.0). Market buys fill at `ask * (1 + slippage_rate)`, sells at `bid * (1 - slippage_rate)`. This is a conservative approximation; real slippage depends on order book depth, size, and volatility.
- **No partial fills or rejection.** A market order fills in full at once; a limit order that the market already crosses fills at once at the market-order price (with slippage) but never past its limit; otherwise it rests until the market crosses it, then fills in full at its limit price. Live orders may partially fill, queue, or be rejected.

When presenting paper results to the user, note that partial fills and order book dynamics are not simulated. If slippage is set to 0.0 (default), remind the user that live market orders will fill at worse prices.

## Baseline Workflow

Create `sandbox` once in a separate Bash call. Stop if setup fails. Skip setup on later runs in this workspace.

```bash
set -e
kraken workspace create sandbox --capital 10000 --mode paper \
  --fee-rate "${PAPER_FEE_RATE:?Set PAPER_FEE_RATE to your chosen fee fraction}" --currency USD --slippage-rate 0.001 -o json
```

After setup succeeds, run the baseline block.

```bash
(
  set -euo pipefail
  kraken --workspace sandbox paper buy BTCUSD 0.01 -o json
  kraken workspace status sandbox -o json
  kraken --workspace sandbox paper sell BTCUSD 0.005 --type limit --price 70000 -o json
  kraken --workspace sandbox paper orders -o json
  kraken --workspace sandbox paper history -o json
)
```

## Reset Between Runs

After the user confirms, run `kraken workspace reset sandbox --yes -o json`. Once it succeeds, repeat the baseline block.

## Migration Rule

Only move a strategy to live trading after:
1. repeated paper runs with stable behavior
2. explicit user sign-off
3. `--validate` checks pass for live order payloads

If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
