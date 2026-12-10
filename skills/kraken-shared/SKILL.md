---
name: kraken-shared
version: 1.1.0
description: "Shared runtime contract for kraken-cli: auth, invocation, parsing, and safety."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
---

# kraken-shared

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

**This tool is experimental. Commands execute real financial transactions on the Kraken exchange. Test with `kraken paper` before using real funds. See `DISCLAIMER.md` for full terms.**

## Invocation Contract

Always call:

```bash
kraken <command> [args...] -o json 2>/dev/null
```

Rules:
- Parse `stdout` only.
- Treat `stderr` as diagnostics.
- Exit code `0` means success.
- Non-zero exit means failure with JSON envelope in `stdout`.
- Streaming commands (`session start`, `record`, `ws`, `streamd`) emit JSONL: match lines by their `"type"` field (e.g. scan for `"type":"session_started"` to get the session handle) — never assume a line position, because live market frames interleave on `stdout`.
- Probe capability, not version, at the start of a loop: `kraken session --help >/dev/null 2>&1` exits `0` on a build that speaks this contract and `2` on an older one — `kraken --version` cannot tell them apart across a vocabulary change.
- Market-data field names are readable (`last_price`, not `c[0]`). `ticker` and the `fees`/`fees_maker` maps of `volume` key on Kraken's INTERNAL pair name (`XXBTZUSD`, not `BTCUSD`) — reach their fields with `.[]` or `to_entries`, never a hardcoded key. `ohlc`/`trades`/`spreads` reshape to `{pair, …}`: fold the named row array (`.candles`/`.trades`/`.spreads`) directly, never the whole object — `ohlc` keeps a sibling `last` cursor that poisons naive iteration. `orderbook` drops the wrapper to top-level `.asks`/`.bids`.
- Validate every number a READ produces before it gates an order or lands in a reason. On an empty or failed read, record `kraken session note --kind alert --reason "READ failed: ..."` and end the step — never interpolate a failed read into a reason, or the decision log fills with plausible-looking false evidence.

In Spot order reads, Kraken can return `descr.aclass: "forex"` for ordinary spot pairs such as BTC/USD. Use `descr.pair` to identify the pair; it holds Kraken's pair name, such as `XBTUSD`.

The Spot reads `open-orders`, `closed-orders`, `query-orders`, `trades-history`, `query-trades`, `positions`, `ledgers`, `query-ledgers`, `trades` and `spreads` accept `--time-format iso8601` (MCP argument `time_format: "iso8601"`). Read the `*_iso` UTC fields for display and reuse the original cursor for pagination. A zero sentinel or missing time has no ISO field. In paper and live workspaces, omit the option on `open-orders` and `trades-history`. Read `created_at` on open orders and `time` on trade history. Treat L3 MCP timestamps as decimal nanosecond strings.

On older CLIs, `kraken open-orders -o json | jq '.open[].opentm | tonumber | select(. != 0) | floor | todate'` displays opening times at whole-second precision. Use `.closed[].opentm` for `closed-orders` and `.[].opentm` for `query-orders`.

## Authentication

```bash
export KRAKEN_API_KEY="your-key"
export KRAKEN_API_SECRET="your-secret"
```

Optional futures credentials:

```bash
export KRAKEN_FUTURES_API_KEY="your-futures-key"
export KRAKEN_FUTURES_API_SECRET="your-futures-secret"
```

Public market data and paper fills need no credentials. Copying Spot account fees with `--fee-rates-from PAIR` requires a Spot key with Query Funds.

## Error Routing

Check `verify_first` before routing on `.error`. When true, the write may have executed and any `retryable` field is false. A Spot write over REST or WebSocket can return this flag under `rate_limit` or `auth`. For a placement, check both `open-orders` and `closed-orders` with the original `--cl-ord-id` as in Duplicate Order Prevention in `kraken-error-recovery`. For other writes, verify the affected state before retrying.

- `auth`: re-authenticate
- `rate_limit`: with `verify_first: true`, `suggestion` asks for the state check above. Otherwise use `suggestion` and `docs_url` to adapt.
- `network`: retry with exponential backoff; if `verify_first` is `true`, check order or transfer state first
- `validation`: fix inputs, do not retry unchanged request
- `api`: if `verify_first` is true, check the write’s state before retrying. When a read returns `retryable: true`, retry after a delay and increase it on successive failures. For `non_ecp`, follow the rule below. For `margin_pool_unavailable`, wait for the pool to replenish before submitting the order again. For other recognized codes, follow the matching section in `kraken-error-recovery` using the returned facts. For an unclassified refusal, correct the request and do not resend it unchanged.
- `code`, on an order rejection: follow the action for that code in `agents/error-catalog.json`. For `non_ecp`, stop and show the message to the user. Do not retry the order or change its pair.

## Safety

The catalog marks 46 commands as `dangerous: true`. Always check the `dangerous` field in `agents/tool-catalog.json` before executing a command. Two more carry `effect: local_or_live` and `dangerous: false`, because one argument points them at the real account: `workspace create --mode live` and `recipe run --real-account`. Treat them as dangerous whenever that argument is set.

Require explicit human approval before:
- live buy or sell orders (spot and futures)
- order amendments, edits, and batch operations
- cancel and cancel-all operations
- withdrawals and wallet transfers
- `kraken deposit addresses`, which can generate a new address
- `kraken export-report`, which queues an export on the account
- earn allocate/deallocate
- subaccount transfers
- WebSocket order mutations
- `kraken workspace promote`, which switches a paper workspace to live, and `kraken workspace create --mode live` or `kraken recipe run --real-account`
- `kraken workspace reset` and `kraken paper reset`
- `kraken auth switch` and `kraken auth reset`, which change or delete the key that signs every request
- `kraken auth set`, which replaces the stored key without asking

Never start `kraken auth login`. It is a browser sign-in for a person, and it refuses to run without a terminal.

Never state a live fee rate from training data or from a skill. Read it with `kraken fees <PAIR> -o json`. A paper workspace charges its own `maker_fee_rate` and `taker_fee_rate`: read them with `kraken workspace show -o json`.

Use paper trading for dry runs. For offline setup, set `PAPER_FEE_RATE` to the flat fraction the user wants to simulate, or supply both role-specific rates. To simulate one Spot pair at the account’s current maker and taker rates, add `--fee-rates-from BTC/USD` on `workspace create` or `workspace reset` (also `paper init` or `paper reset`). This signs a `TradeVolume` read with Spot Query Funds credentials and stores both rates locally.

```bash
kraken workspace create sandbox --capital 10000 --mode paper --fee-rate "$PAPER_FEE_RATE" -o json &&
  export KRAKEN_WORKSPACE=sandbox
```

If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
