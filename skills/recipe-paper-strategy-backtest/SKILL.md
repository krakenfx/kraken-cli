---
name: recipe-paper-strategy-backtest
version: 1.0.0
description: "Backtest a trading strategy using paper trading against live prices."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "recipe"
    domain: "strategy"
  requires:
    bins: ["kraken"]
    skills: ["kraken-paper-strategy"]
---

# Paper Strategy Backtest

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

> **PREREQUISITE:** Load the following skill to execute this recipe: `kraken-paper-strategy`

Run a strategy through multiple paper runs to validate consistency before live deployment.

## Important: Paper Results May Overstate Live Performance

Paper trading charges a configurable maker rate on resting limit fills and a taker rate on market fills, plus optional flat-rate slippage on market orders (see `kraken-paper-strategy`). However, it does not simulate partial fills, order book depth, or latency. Live trading on Kraken has maker/taker fees that vary by tier and pair, depth-dependent slippage, and possible partial fills on limit orders. Enable `--slippage-rate` (e.g., `0.001` for 0.1%) at `workspace create` for more conservative estimates. A strategy that is only marginally profitable on paper with fees and slippage enabled is likely unprofitable live.

## Steps

1. Define strategy parameters (pair, entry/exit rules, position size)
2. Initialize paper account: `kraken workspace create sandbox --capital 10000 --mode paper --fee-rate "${PAPER_FEE_RATE:?Set PAPER_FEE_RATE to your chosen fee fraction}" --slippage-rate 0.001 -o json`. Stop the recipe if creation fails.
3. Round 1: execute strategy logic with `kraken --workspace sandbox paper buy ...` and `kraken --workspace sandbox paper sell ...`
4. Record round 1 results: `kraken workspace status sandbox -o json 2>/dev/null` + `kraken --workspace sandbox paper history -o json 2>/dev/null`
5. Reset: `kraken workspace reset sandbox -o json --yes 2>/dev/null`
6. Round 2 with same parameters at a different time (different market conditions)
7. Record round 2 results
8. Repeat for 3-5 rounds minimum
9. Compare results: win rate, average P&L per trade, max drawdown, Sharpe-like ratio
10. If results are consistent and positive, the strategy is a candidate for live promotion
11. If results vary wildly, adjust parameters and re-test

If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
