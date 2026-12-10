---
name: kraken-error-recovery
version: 1.0.0
description: "Handle order failures, network errors, and duplicate submissions safely."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
    skills: ["kraken-shared"]
---

# kraken-error-recovery

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill for:
- recovering from failed order submissions
- preventing duplicate orders after an uncertain submission
- handling partial fills and stuck states
- building resilient agent loops

## Error Categories

Parse the `.error` field from the JSON response:

| Category | Meaning | Recovery |
|----------|---------|----------|
| `auth` | Credentials invalid or expired | Restore authentication. If `verify_first` is true, check the original write before any retry. |
| `rate_limit` | Too many requests | If `verify_first` is true, `suggestion` calls for a state check and `retryable` is false. Otherwise follow the limit guidance in `suggestion` and `docs_url`. |
| `network` | Connection failed, or the response was lost after sending (`verify_first: true`) | Retry with backoff; with `verify_first`, see Duplicate Order Prevention |
| `validation` | Invalid request parameters | Fix inputs, do not retry unchanged. If `code` is present, its section below gives the fix. |
| `api` | Exchange-side rejection | If `verify_first` is true, check the write’s state before any retry. If a read returns `retryable: true`, follow its backoff suggestion. For `non_ecp`, stop and show the message to the user. Do not retry the order or change its pair. For `margin_pool_unavailable`, wait before sending the same order again. For other recognized codes, follow the matching section below using the returned facts. For an unclassified refusal, correct the request and do not resend it unchanged. |

## Order Below Minimum

An order under the pair's minimum returns `code: "order_below_minimum"` and the pair's limits:

```json
{ "error": "api", "code": "order_below_minimum", "pair": "BTCUSD", "ordermin": "0.00006", "costmin": "0.5", "lot_decimals": 8, "message": "EGeneral:Invalid arguments:volume minimum not met" }
```

Set the volume to `ordermin` or more, and round it to `lot_decimals`. Keep the cost (volume × price) at `costmin` or more. If the limit fields are absent, read them with `kraken pairs --pair <PAIR> -o json` (add `--asset-class tokenized_asset` for an xStocks pair). That command lists the limits as numbers. Kraken refused the order, so no order exists: send the corrected order as a new order.

## Spend Below Minimum

A fee-inclusive buy budget that falls below the pair limits returns `spend_below_minimum` before submission.

```json
{ "error": "validation", "code": "spend_below_minimum", "pair": "BTC/USD", "ordermin": "0.00006", "costmin": "0.5", "lot_decimals": 8, "message": "Validation error: the budget buys less than the minimum volume of 0.00006 BTC" }
```

Raise `spend` within your trading budget and preview it with `kraken fees <PAIR> --spend <Q>`. For a limit buy, use the same `--price` in the preview. The base volume rounded down to `lot_decimals` must reach `ordermin`. When the pair lists `costmin`, the order value before fees must also reach it. Once the preview fits, retry the buy with the larger `--spend`.

## Margin Rejections

Use the margin rejection code to choose the next step:

- `margin_pool_unavailable`: Kraken's margin pool has no funds now. The account is not the cause, and no order exists. Wait, then send the order again. Do not change the order.
- `insufficient_margin`: the account's margin does not cover the order. The envelope gives `required` (the order cost divided by the leverage) and `available` (the account's free margin), both in `asset`. Reduce the volume until `required` is at or below `available`, or add funds. A lower leverage raises `required`. If `required` is already at or below `available`, the account's margin level is the limit: close margin positions or add funds. If the amounts are absent, read `free_margin_original` (else `free_margin`) with `kraken trade-balance --asset <QUOTE> -o json`.

- `non_ecp` means account eligibility restricts this market to reducing positions. Stop and show the error message to the user. Do not retry the order or change its pair. Eligible US retail clients can select **Unlock** on the Kraken Pro Spot & Margin order form. Once approved, the user can list retail pairs with `kraken pairs --execution-venue bitnomial_exchange -o json` and choose the pair name it prints, for example `BTC/USD:BTNL`. [Kraken Pro onboarding](https://support.kraken.com/articles/unlock-us-margin-trading) · [Retail margin pairs](https://api.kraken.com/0/public/AssetPairs?execution_venue=bitnomial_exchange)

## Trailing Offset Sign

On `order buy`, `order sell` and `order batch`, a trailing stop whose offset starts with `-` (`-5%`), or is an absolute price (`500`), returns `"error": "validation"` and `"code": "trailing_offset_sign"`. The CLI did not send the order. The offset is a distance from the market price, not a stop price. Kraken needs it with `+` on buy and on sell, and the order side sets the direction. Send the order again with the distance as `+5%` (percent) or `+500` (quote currency). The same rule applies to `--close-price` on a trailing-stop close leg. On `trailing-stop-limit`, `--price2` is the limit offset and takes `+` or `-`.

## Duplicate Order Prevention

If order submission returns any error with `verify_first: true`, Kraken may have received the order. Wait 2 seconds, then check both lists with the original `--cl-ord-id` before resubmitting:

```bash
kraken open-orders --cl-ord-id "<ID>" -o json 2>/dev/null
kraken closed-orders --cl-ord-id "<ID>" -o json 2>/dev/null
```

An order sent without a `--cl-ord-id` (a live workspace refuses one) cannot be told apart from older orders with the same pair, side and volume, and a live workspace's `open-orders` lists only orders the exchange acknowledged. Do not resend it: stop and ask a human to check the real account.

If the order appears in either list, it reached the exchange: do not resubmit it. Its `status` and `volume_executed` show what it did (`--trades` adds its fill IDs). A canceled or expired order with nothing executed can be placed again as a new order with a new `--cl-ord-id`, so a later lookup cannot match the old one. For futures orders, withdrawals, transfers and Earn moves, use the lookups in the `network` entry of `agents/error-catalog.json`.

## Client Order ID for Idempotency

Use `--cl-ord-id` to tag orders with a unique identifier:

```bash
kraken order buy BTCUSD 0.001 --type limit --price 50000 --cl-ord-id "dca-2024-01-15-001" -o json 2>/dev/null
```

If the submission fails, look it up by that ID as in Duplicate Order Prevention.

Cancel by client order ID if needed:

```bash
kraken order cancel --cl-ord-id "dca-2024-01-15-001" -o json 2>/dev/null
```

## Network Error Recovery Pattern

```
1. Submit the write (capture exit code and response)
2. If the write returned any error with verify_first: true:
   a. Wait 2 seconds
   b. Look up the state the command meant to change:
      - a placement: open-orders and closed-orders by cl-ord-id
        (no cl-ord-id → stop and ask a human)
      - a cancel by exchange order ID: query-orders <TXID>, the order's status
      - a cancel by client order ID: open-orders and closed-orders with --cl-ord-id <ID>
      - a cancel by numeric userref: open-orders and closed-orders with --userref <N>
        (check the status of every matching order)
      - an amend: query-orders <TXID>, the fields the amend set
      - an Earn move: earn allocations for the strategy_id
        (the `network` entry of agents/error-catalog.json says what to compare)
      - a futures write: futures open-orders or futures positions
      - a withdrawal or transfer: withdrawal status and ledgers
        (futures transfers for a futures wallet transfer)
   c. If the change is there → it reached the exchange, do not resend
      (a placement canceled or expired with nothing executed → place it
      again with a new cl-ord-id)
   d. If it is absent → safe to retry
3. In case d, retry a placement with the same cl-ord-id
```

## Rate Limit Recovery

The CLI returns rate limit errors immediately with no internal retry. The error includes actionable fields for the agent to decide next steps.

A Spot write over REST or WebSocket can return `rate_limit` or `auth` with `verify_first: true`. A rate-limit `suggestion` then asks for a state check and `retryable` is false. For a placement, check both `open-orders` and `closed-orders` with the original `--cl-ord-id` as in Duplicate Order Prevention. For a cancel, check each uncertain target by the identifier sent (step 2b above).

When the rate limit is retryable:

1. Read `suggestion` for guidance on the limit and `docs_url` for the relevant Kraken documentation.
2. Decide whether to retry (and when), reduce request frequency, or switch to WebSocket streaming for real-time data.
3. Resume with a single test call before continuing the loop.

```bash
# { "error": "rate_limit", "suggestion": "...", "docs_url": "...", "retryable": true }
kraken status -o json 2>/dev/null
```

A successful `status` call confirms public API connectivity. Resume other calls according to their own limits.

## Partial Fill Handling

Limit orders may partially fill. Check order status:

```bash
kraken query-orders <TXID> -o json 2>/dev/null
```

The result is keyed by txid. Fields: `volume` (requested volume), `volume_executed` (filled volume), `status` (`open`, `closed`, `canceled`, `expired`, ...). `query-orders`, `open-orders` and `closed-orders` publish the same order shape.

If partially filled and the remaining volume is needed, amend or place a new order for the remaining amount.

## Stuck Order Resolution

An order stuck in `open` state that should have filled or been canceled:

1. Check the order:
   ```bash
   kraken query-orders <TXID> -o json 2>/dev/null
   ```
2. If still open, cancel:
   ```bash
   kraken order cancel <TXID> -o json 2>/dev/null
   ```
3. Verify cancellation:
   ```bash
   kraken open-orders -o json 2>/dev/null
   ```

## Hard Rules

- Verify any order that returned `verify_first: true` before resubmitting it.
- Resubmitting, amending or cancelling a live order needs the same explicit user approval as the original order, unless the agent runs at autonomy level 4+.
- Use `--cl-ord-id` for all orders in automated loops.
- On auth errors, stop all activity and re-authenticate.
- Log every error and recovery action for post-session audit.
- If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
