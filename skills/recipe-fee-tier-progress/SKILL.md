---
name: recipe-fee-tier-progress
version: 1.0.0
description: "Track 30-day trading volume progress toward the next fee tier."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "recipe"
    domain: "portfolio"
  requires:
    bins: ["kraken"]
    skills: ["kraken-fee-optimization"]
---

# Fee Tier Progress

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

> **PREREQUISITE:** Load the following skill to execute this recipe: `kraken-fee-optimization`

Check the current fee tier and how far the account is from the next one.

## Steps

1. Get the rates and the next tier: `kraken fees BTCUSD -o json 2>/dev/null`
2. Read the current rates: `pairs[0].maker_pct` and `pairs[0].taker_pct`
3. Read the next tier: `pairs[0].next_tier`. It is `null` at the top tier, and the string `"not_reported"` when Kraken's schedule does not name it
4. Read each threshold of the next tier in `next_tier.reached_by`: `metric`, `threshold`, `current` and `remaining`. Any one threshold reaches the tier. `reached_by` is the string `"not_reported"` when the tier lists no documented threshold
5. Present the facts: current rates, `tier_inputs`, the next tier's rates and the remaining amount for each threshold

Never suggest trading more to reach a tier.

If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
