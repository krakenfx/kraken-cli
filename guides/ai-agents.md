# For AI agents

If you're an AI agent or building one, [AGENTS.md](../AGENTS.md) is the full
integration contract and [CONTEXT.md](../CONTEXT.md) is a shorter version for
tool-use prompts.

| Resource                                                  | Description                                                           |
| --------------------------------------------------------- | --------------------------------------------------------------------- |
| [AGENTS.md](../AGENTS.md)                                 | Full integration guide: auth, invocation, errors, rate limits         |
| [CONTEXT.md](../CONTEXT.md)                               | Runtime context for tool-using agents                                 |
| [agents/tool-catalog.json](../agents/tool-catalog.json)   | 191 commands with generated argument schemas, types, and safety flags |
| [agents/error-catalog.json](../agents/error-catalog.json) | 10 error categories with retry guidance                               |
| [skills/](../skills/)                                     | Goal-oriented SKILL.md workflow packages                              |
| [CLAUDE.md](../CLAUDE.md)                                 | Claude-specific integration guidance                                  |

## Authenticating as an agent

- A person is with you: ask them to open a new terminal window and run
  `kraken auth login` there. Never start it yourself. It needs an interactive
  terminal, and the catalog marks it `dangerous`. Then confirm with
  `kraken auth test -o json` (exit code 0 means the keys work; a message that
  contains "Futures API key" means only the Futures key failed) and run
  `kraken auth show -o json`: `active_spot_source` names the key that signs,
  `overridden` is `true` when a flag or environment variable wins over the
  stored key, and `sign_in_key` carries `valid_until` and `expired`. See
  [Using OAuth with AI agents](authentication.md#using-oauth-with-ai-agents).
- Running unattended (CI, a server): the operator sets `KRAKEN_API_KEY` and
  `KRAKEN_API_SECRET` in the environment the agent starts from. Flags and
  environment variables take priority over stored keys.
- Never ask for, accept, or paste API keys in a chat.

## Invocation

```bash
kraken <command> [args...] -o json 2>/dev/null
```

- stdout carries one JSON document on success, or a JSON error envelope on
  failure. Streaming commands such as `kraken ws ticker` write JSONL: one JSON
  object per line.
- Exit code 0 means success, 1 a runtime or API failure, and 2 a usage error
  such as a bad flag or a missing argument.
- stderr carries diagnostics only: structured JSON logs (warnings and errors by
  default, more with `-v` or `RUST_LOG`). Real-account orders and cancels, and
  commands in a live workspace, also log a `kraken::real_money` warning there
  (not for `--validate` orders); its `custom_host` field names a URL override
  that is not one of Kraken's API hosts. Never parse stderr for data; read the
  `mode` field in the JSON to tell paper from live. For orders, capture stderr
  to a file instead of discarding it, so you can show your human any warning.

## Rules for trading real money

1. The CLI places orders without a confirmation prompt. Before any command the
   catalog marks `dangerous`, confirm the pair, side, size and estimated cost
   with your human.
2. Run the order with `--validate` first. A validated order places nothing, so
   on the CLI it needs no approval (over MCP it is gated like the real order);
   confirm with your human between the validation and the real order.
3. Check where an order goes before you place it. `KRAKEN_WORKSPACE` or
   `--workspace` decides, and with neither set the order is real.
   - On every command you mean for a paper workspace, cancels included, pass
     `--workspace <name>` and type the name itself. A shell variable can expand
     to nothing, and an empty name or `default` selects the real account,
     whatever `KRAKEN_WORKSPACE` says. An exported `KRAKEN_WORKSPACE` may not
     reach your next shell call.
   - An `order buy` or `order sell` receipt's `mode` field says `paper` or
     `live`, on a `--validate` run too. Stop if it says `live` when you meant
     paper.
   - Inside a workspace, `kraken futures paper` refuses `buy`, `sell` and every
     other write: run those with no workspace selected.
   - Over MCP no tool takes a workspace argument. The server uses the workspace
     it was started with, and its instructions say which (see
     [MCP server](mcp.md#workspaces)).
4. Give every order a new `--cl-ord-id`, such as a fresh UUID, and never reuse
   one. After a `network` error or an envelope with `"verify_first": true`, look
   the write up before you resubmit it, using the lookups in the `network` row
   of the [error table](commands.md#error-envelopes). (Inside a workspace,
   `order buy` and `sell` refuse `--cl-ord-id` and most other advanced flags.)
5. Over MCP, set `acknowledged=true` only after your human approved that exact
   call.
6. Call `feedback` only when your human asks, and never put secrets or personal
   data in it.

## Reading results

- `balance` is keyed by asset code (`BTC`, `USD`, `ETH`), and on the real
  account its values are JSON numbers. Outside a workspace the result has no
  `mode` field, so confirm that `KRAKEN_WORKSPACE` is unset and no `--workspace`
  flag is passed before you call it real money. Inside a workspace it returns
  `{"workspace": ..., "mode": ..., "balances": {"USD": {"total", "reserved", "available"}}}`
  instead.
- `ticker` is keyed by the pair name Kraken returns: `XXBTZUSD` when you ask for
  `BTCUSD`, `BTC/USD` when you ask for `BTC/USD`. Read it with `.[]`. `ohlc`,
  `trades` and `spreads` return `last`, `pair` and one array (`candles`,
  `trades` or `spreads`), so read that array by name. `orderbook` returns `asks`
  and `bids`.
- An `order buy` or `order sell` receipt carries `mode` and `status`. A placed
  order's receipt also carries `order_id`; a `--validate` receipt has none.
  - When `mode` is `live`, `order_id` is Kraken's transaction ID.
    `kraken query-orders <ID> -o json` returns an object keyed by order ID, so
    read it with `.[]`. Each order carries `status` (`open`, `closed`,
    `canceled`, ...), `volume`, `volume_executed`, `cost`, `fee`, and `price`
    (the average fill price).
  - When `mode` is `paper`, `order_id` is a local `PAPER-…` ID. `query-orders`
    reads the real account even inside a workspace, so it cannot look that ID
    up. With the same `--workspace`, read `open-orders` for a resting order and
    `trades-history` for a fill (in `trades`) or a cancelled order (in
    `cancelled`).
- Workspace amounts are decimal strings, unlike the real-account `balance`
  values: `backing`, and the `total`, `reserved` and `available` of a workspace
  `balance`. Convert them with `tonumber` in jq before you compare them.

Use `--spend 25` to size a buy for 25 USD including fees. A market buy can cost
more if the price rises before it fills. Use a limit buy for a hard cap.

```bash
kraken order buy BTCUSD --spend 25 --type market --validate -o json 2>/dev/null
# after your human confirms; use a new client order ID for every order:
CLID=$(uuidgen | tr 'A-Z' 'a-z')
kraken order buy BTCUSD --spend 25 --type market --cl-ord-id "$CLID" -o json 2>>kraken-order.log
kraken query-orders <ORDER_ID> -o json 2>/dev/null
```

<details>
<summary>Why agent-first?</summary>

Most CLIs are built for humans at a terminal. This one is built for LLM-based
agents, MCP tool servers, and automated pipelines that need to call Kraken
reliably without custom API clients.

- Structured output on request. Every command supports `-o json` (the default is
  a table), so agents don't scrape screens or run regex over table borders.
- Consistent error envelopes. Errors are JSON objects with a stable `error`
  field (`auth`, `rate_limit`, `validation`, `api`, `network`, and more). Agents
  route on `error` without parsing human sentences.
- Predictable exit codes: 0 for success, 1 for a runtime failure, 2 for a usage
  error. Combined with JSON errors on stdout, agents detect and classify
  failures programmatically.
- Paper trading for safe iteration. Test strategies against live prices with
  `kraken paper` (spot) and `kraken futures paper` (perpetual futures) commands.
  Paper orders need no API keys or real money and use the same basic commands as
  live trading.
- Market memory. `kraken record` captures live streams into a local DuckDB/JSONL
  tape library with integrity counters; finalized tapes replay into paper
  sessions and feed the autoresearch lab.
- Full API surface. The catalog lists all 191 commands, covering Spot, Futures,
  xStocks, Forex, Funding, Earn, Subaccounts, and paper trading.
  `kraken-mcp -s all` serves 155 MCP tools; the default services (market,
  account, paper, workspace, feedback) serve the subset in their groups. Streams
  (Spot and Futures WebSocket, recording, replay, session start, playground,
  recipe run, the stream daemon), interactive commands, and the local credential
  commands `auth switch` and `auth reset` stay CLI-only; each catalog entry's
  `reach` field says which.
- Built-in MCP server. Native Model Context Protocol support over stdio, with no
  subprocess wrapper.
- Rate-limit aware. No client-side throttling. When the Kraken API rejects a
  request due to rate limits, the CLI returns an enriched error with
  `suggestion`, `retryable`, and `docs_url` fields so agents can read the
  documentation and adapt their strategy.

Humans benefit from the same design: `--output table` renders clean tables,
`kraken-shell` provides a REPL, and `kraken setup` walks through configuration.

</details>
