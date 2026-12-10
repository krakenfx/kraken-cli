---
name: recipe-start-dca-bot
version: 1.0.0
description: "Set up and run a dollar cost averaging bot from paper test to live."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "recipe"
    domain: "strategy"
  requires:
    bins: ["kraken"]
    skills: ["kraken-dca-strategy", "kraken-paper-to-live"]
---

# Start a DCA Bot

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

> **PREREQUISITE:** Load the following skills to execute this recipe: `kraken-dca-strategy`, `kraken-paper-to-live`

Set up a dollar cost averaging bot that buys a fixed dollar amount of BTC at regular intervals.

> **CAUTION:** Live orders spend real money. Paper-test first, then promote with explicit approval.

## Steps

1. Initialize paper account: `kraken workspace create sandbox --capital 10000 --mode paper --fee-rate "${PAPER_FEE_RATE:?Set PAPER_FEE_RATE to your chosen fee fraction}" -o json`. Stop the recipe if creation fails.
2. Before each paper buy, quote its $100 budget with `VOLUME=$(set -o pipefail; kraken --workspace sandbox fees BTCUSD --spend 100 -o json | jq -er '.volume')`. Stop the recipe if the quote or volume lookup fails.
3. Use the quoted volume for one buy with `kraken --workspace sandbox paper buy BTCUSD "$VOLUME" -o json`. Repeat steps 2 and 3 for five buys in total.
4. Check paper results: `kraken workspace status sandbox -o json 2>/dev/null`
5. Review paper trade history: `kraken --workspace sandbox paper history -o json 2>/dev/null`
6. Run the live steps with no workspace active: `unset KRAKEN_WORKSPACE` in the shell that runs them, or prefix each live command with `KRAKEN_WORKSPACE=`. Inside a paper workspace, `balance` and `trades-history` read the paper ledger and `order buy` fills on paper.
7. Verify live credentials: `kraken auth test -o json 2>/dev/null`
8. Check live balance: `kraken balance -o json 2>/dev/null`
9. Size the live buy with the account's taker rate, as in "Live DCA Single Buy" of `kraken-dca-strategy`, then validate it: `kraken order buy BTCUSD $VOLUME --type market --validate -o json 2>/dev/null`
10. Execute first live buy (requires human approval): `kraken order buy BTCUSD $VOLUME --type market -o json 2>/dev/null`
11. Verify fill: `kraken trades-history -o json 2>/dev/null`

If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
