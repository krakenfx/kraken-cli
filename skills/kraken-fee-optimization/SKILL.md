---
name: kraken-fee-optimization
version: 1.0.0
description: "Read live fee rates and tiers, and cut fees with maker orders, fee currency choice, and fee-aware sizing."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
---

# kraken-fee-optimization

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill for:
- reading the account's live maker and taker rate for a pair
- using post-only orders to guarantee maker rates
- reading how the 30-day fee tier is set
- choosing the fee currency
- sizing an order so the fee fits the budget

## Read Your Fee Rate

Rates depend on the account's tier and the pair. A rate holds until the tier or a fee promotion changes, and promotions are not reported, so read it again before a large order:

```bash
kraken fees BTC/USD AAPLx/USD -o json 2>/dev/null
```

- Each entry in `pairs` carries the pair as you typed it, `maker_pct` and `taker_pct`. Rates are percent strings: `"0.1234"` means 0.1234%. A negative maker rate is a rebate.
- `next_tier` gives the next tier's `maker_pct` and `taker_pct`, and in `reached_by` how far each threshold is (`remaining`). It is `null` at the top tier and `"not_reported"` when Kraken's schedule does not name it; `reached_by` is `"not_reported"` when the tier lists no documented threshold.
- `volume_30d` and `tier_inputs` are account-wide. Without a pair, `kraken fees` returns only these.

Stablecoin and FX pairs have their own schedule, so rates differ by pair.

Read perpetual rates with `kraken fees PF_XBTUSD -o json`. For a side-by-side comparison, `kraken fees BTC/USD PF_XBTUSD -o json` returns the current fees and next tier for each pair.

## How the Tier Is Set

`tier_inputs` holds the three values Kraken checks: 30-day spot volume, 30-day futures volume and assets on platform. A tier lists a threshold for each, and meeting any one of them is enough: an account can reach a tier on assets alone. See [Get Trade Volume](https://docs.kraken.com/api/docs/rest-api/get-trade-volume).

## Maker vs Taker

- **Taker**: you remove liquidity (market orders, limit orders that fill immediately). Higher fee.
- **Maker**: you add liquidity (limit orders that rest on the book). Lower fee, sometimes zero or negative.

## Post-Only Orders

Force maker execution by rejecting orders that would immediately fill:

```bash
kraken order buy BTCUSD 0.001 --type limit --price 50000 --oflags post -o json 2>/dev/null
```

If the order would cross the spread and fill as taker, it is rejected instead. This guarantees maker fees on every fill.

## Fee Currency

An order flag picks the currency the fee is charged in:

| Flag | Fee charged in |
|------|---------------|
| `fciq` | Quote currency (e.g., USD) |
| `fcib` | Base currency (e.g., BTC) |

```bash
kraken order sell BTCUSD 0.001 --type limit --price 50000 --oflags fciq --validate -o json 2>/dev/null
```

Set the flag whenever the fee currency matters. Without a flag, a buy and a sell both pay in the quote currency: Kraken applies `fciq` to an unflagged sell, although its [Add Order](https://docs.kraken.com/api/docs/rest-api/add-order) docs say base. The `cost` block of `kraken fees --side` and `--validate` assumes the same. The `oflags` field of a placed order shows the preference Kraken applied.

## Fee-Aware Order Sizing

The fee is charged on top of the order cost. To see what one order costs, as maker and as taker:

```bash
kraken fees BTC/USD --side buy --volume 0.001 --price 50000 -o json 2>/dev/null
```

The `cost` block gives `fee_if_maker`, `fee_if_taker`, `total_if_maker`, `total_if_taker`, `fee_currency` and `likely_role`; each fee and total is what Kraken's ledger books for one fill. A live `order ... --validate` returns the same block for spot market orders and limits at an absolute price. For a buy funded with a quote-currency budget, ask for the base quantity and both possible totals in one read:

```bash
kraken fees BTCUSD --spend 50 --price 50000 -o json
kraken order buy BTCUSD --spend 50 --price 50000 --validate -o json
```

Sizing reserves room for each partial fill to round separately, then rounds the volume down to a tradable lot. In a paper workspace the quote uses that workspace's rates. A market price can move before execution. The ledger entry's `fee` (`kraken ledgers`) records the charge for each fill. The trade's `fee` uses the pair's precision and can show more decimals (0.01575 against a booked 0.0158). It is in the quote currency even with `fcib`.

## Fees Paid

Use `kraken fees paid <ORDER_ID> -o json` for a filled order, or `kraken fees paid --start <UNIX_SECONDS> --end <UNIX_SECONDS> -o json` for a time range. The read-only `kraken_fees_paid` tool accepts the same inputs. Each order shows maker and taker base volume. The `totals` object groups the booked fees by ledger currency.

The receipt reads the whole Spot account. Select `--workspace default` when a named workspace is active.

## Batch Orders

A batch places related orders in one API call. It saves API calls, not fees:

```bash
kraken order batch orders.json --pair BTCUSD -o json 2>/dev/null
```

## Hard Rules

- Never state a live fee rate from training data or from this skill. Read it with `kraken fees <PAIR> -o json`. A paper workspace charges its own `maker_fee_rate` and `taker_fee_rate`: read them with `kraken workspace show -o json`.
- Report fees as facts. Never suggest trading more to reach a tier.
- Order placement commands are dangerous. Never execute without explicit human approval.
- Always `--validate` before submitting live orders.
- If a post-only refusal has no `code`, follow the uncoded refusal guidance in `kraken-error-recovery`. If the limit price would take liquidity, move it to the passive side of the book. Do not resend the order unchanged.
- If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
