# Command reference

The published catalog contains 191 commands across 15 groups; 155 of them are
callable as MCP tools, and the rest say why they are not. Parameter schemas live
in [agents/tool-catalog.json](../agents/tool-catalog.json). Long-running streams
are in the catalog too, with `reach: stream`, and are documented below or in
[Workspaces, sessions, and research](workspaces.md). They stay CLI-only.

| Group         | Commands | Auth  | Description                                                                                                                                        |
| ------------- | -------- | ----- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| market        | 12       | No    | Ticker, orderbook, OHLC, trades, spreads, asset info, tape library                                                                                 |
| account       | 20       | Yes   | Balances, orders, trades, ledgers, positions, fees, exports                                                                                        |
| trade         | 9        | Yes   | Order placement, amendment, cancellation (spot, xStocks, forex)                                                                                    |
| funding       | 10       | Yes   | Deposits, withdrawals, wallet transfers                                                                                                            |
| earn          | 6        | Yes   | Staking strategies and allocations                                                                                                                 |
| subaccount    | 2        | Yes   | Create subaccounts, transfer between accounts                                                                                                      |
| futures       | 39       | Mixed | Futures market data and trading                                                                                                                    |
| futures-paper | 17       | No    | Futures paper trading simulation with live prices                                                                                                  |
| futures-ws    | 9        | Mixed | Futures WebSocket streaming                                                                                                                        |
| websocket     | 17       | Mixed | Spot WebSocket v2 streaming and request/response                                                                                                   |
| paper         | 17       | Mixed | Spot paper trading simulation with live prices, P&L explanation, and the Autoresearch Lab                                                          |
| workspace     | 25       | Mixed | Strategy workspaces, recorded sessions, recipes, and extension scaffolds: per-strategy ledgers, session windows, decision logs, reports, promotion |
| feedback      | 1        | No    | Product feedback upload to Kraken                                                                                                                  |
| auth          | 6        | Mixed | OAuth browser sign-in and credential management                                                                                                    |
| utility       | 1        | No    | Interactive setup (the REPL is the `kraken-shell` binary)                                                                                          |

46 commands are marked `dangerous`: orders and cancels (including the `ws` order
methods), withdrawals, transfers, deposit addresses, staking, futures
leverage/PnL/subaccount settings, export requests, retrieval and deletion,
subaccount creation, paper and workspace resets, workspace promotion, browser
sign-in, and storing, switching or resetting the stored key. The CLI places
orders without a confirmation prompt; only some destructive commands, such as
`cancel-all` and the resets, ask first (skip the question with `--yes`). The MCP
server gates the ones it serves (see
[Approval for dangerous calls](mcp.md#approval-for-dangerous-calls)). The
authoritative list is the `dangerous` field in
[agents/tool-catalog.json](../agents/tool-catalog.json).

## What you can trade

Spot crypto, xStocks and forex share `kraken order` (add
`--asset-class tokenized_asset` for xStocks; forex pairs such as `EURUSD` need
no asset class to trade). Futures use `kraken futures order` with a separate
Futures API key, and Earn has its own `kraken earn` commands. The spot and
xStocks examples below use `--validate`, so Kraken checks them without placing
them.

| Asset class                                                                  | Instruments                                                                                                                                      | Margin                                                                       | Commands                                              | Example                                                                                            |
| ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------- | ----------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| **Crypto spot**                                                              | 1,400+ pairs (BTC, ETH, SOL, and hundreds more)                                                                                                  | Up to 10x on major pairs                                                     | `kraken order`                                        | `kraken order buy BTCUSD 0.001 --type limit --price 50000 --validate`                              |
| **Tokenized U.S. stocks & ETFs ([xStocks](https://www.kraken.com/xstocks))** | 170+ xStocks: AAPL, NVDA, TSLA, GOOGL, AMZN, MSFT, SPY, QQQ, and more                                                                            | Up to 3x on select xStocks                                                   | `kraken order buy/sell --asset-class tokenized_asset` | `kraken order buy AAPLx/USD 0.1 --type limit --price 200 --asset-class tokenized_asset --validate` |
| **Forex**                                                                    | 12 fiat pairs: EUR/USD, GBP/USD, USD/JPY, AUD/USD, and more                                                                                      | None                                                                         | `kraken order`                                        | `kraken ticker EURUSD --asset-class forex`                                                         |
| **Perpetual futures**                                                        | 200+ contracts: crypto, 3 forex perps (EUR, GBP, CHF), stock, ETF and index perps (AAPL, NVDA, TSLA, SPY, QQQ, US 100), commodities, and pre-IPO | Up to 100x (BTC, ETH, SOL); 10x to 50x on most others; lower in some regions | `kraken futures order`                                | `kraken futures ticker PF_XBTUSD`                                                                  |
| **Inverse & fixed-date futures**                                             | 22 contracts on BTC, ETH, SOL, LTC, XRP: inverse perpetuals (`PI_`), inverse fixed-date (`FI_`), and fixed-date (`FF_`)                          | Varies                                                                       | `kraken futures order`                                | `kraken futures instruments`                                                                       |
| **Earn / staking**                                                           | Flexible, bonded, timed and instant strategies across multiple assets                                                                            | n/a                                                                          | `kraken earn`                                         | `kraken earn strategies --asset ETH`                                                               |

Futures sizes are in contracts: one `PF_XBTUSD` contract is 1 BTC, and `FI_`
contracts are 1 USD each. Fixed-date symbols end in their expiry date
(`YYMMDD`). `kraken futures instruments` lists the contracts that are trading
now. Futures orders have no `--validate`, so rehearse them with
[futures paper trading](paper-trading.md#futures-paper-trading).

A pair key that ends in `:BTNL`, such as `XBTUSD:BTNL` in `kraken ticker --all`,
is a market on the Bitnomial exchange, the venue for US retail margin pairs. It
has its own order book, so its price can differ from the same pair without the
suffix. `kraken pairs --execution-venue bitnomial_exchange` lists these markets
under their display names (`BTC/USD:BTNL`); `ticker` and orders accept either
form.

_xStocks are not available in the U.S. or to U.S. persons. Availability for all
products varies by jurisdiction._

## Market data (public)

| Command                                                                     | Description                                                     |
| --------------------------------------------------------------------------- | --------------------------------------------------------------- |
| `kraken status`                                                             | System status                                                   |
| `kraken whats-new [--skill-cli-version VERSION]`                            | GitHub release notes and links, plus active skill compatibility |
| `kraken server-time`                                                        | Server time                                                     |
| `kraken assets [--asset BTC,ETH] [--asset-class CLASS]`                     | Asset info                                                      |
| `kraken pairs [--pair BTCUSD] [--asset-class CLASS]`                        | Tradable pairs                                                  |
| `kraken ticker <PAIR...> [--asset-class tokenized_asset\|forex]`            | Ticker data                                                     |
| `kraken ohlc <PAIR> [--interval 60] [--asset-class tokenized_asset\|forex]` | OHLC candles                                                    |
| `kraken orderbook <PAIR> [--count 25] [--asset-class tokenized_asset]`      | L2 order book                                                   |
| `kraken orderbook-grouped <PAIR> [--depth 10] [--grouping 1]`               | Grouped order book                                              |
| `kraken trades <PAIR> [--count 1000] [--asset-class tokenized_asset]`       | Recent trades                                                   |
| `kraken spreads <PAIR> [--since TS] [--asset-class tokenized_asset]`        | Recent spreads                                                  |
| `kraken tape list`                                                          | Every recorded tape in the library: ref, backend, state, in use |

## Account data (private)

| Command                                                                                                                                                                                                  | Description                                                                                    |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| `kraken orderbook-l3 <PAIR> [--depth 100]`                                                                                                                                                               | L3 order book                                                                                  |
| `kraken balance [--hide-zero] [--rebase-multiplier rebased\|base]`                                                                                                                                       | All balances                                                                                   |
| `kraken extended-balance`                                                                                                                                                                                | Extended balances (balance, credit, held)                                                      |
| `kraken credit-lines [--rebase-multiplier rebased\|base]`                                                                                                                                                | Credit line details (VIP)                                                                      |
| `kraken trade-balance [--asset USD] [--rebase-multiplier rebased\|base]`                                                                                                                                 | Margin/equity summary                                                                          |
| `kraken open-orders [--trades] [--cl-ord-id ID] [--rebase-multiplier rebased\|base]`                                                                                                                     | Open orders                                                                                    |
| `kraken closed-orders [--start TS] [--end TS] [--offset N] [--userref REF] [--cl-ord-id ID] [--closetime open\|close\|both] [--consolidate-taker] [--without-count] [--rebase-multiplier rebased\|base]` | Closed orders                                                                                  |
| `kraken query-orders <TXID...> [--trades] [--userref REF] [--consolidate-taker] [--rebase-multiplier rebased\|base]`                                                                                     | Query specific orders                                                                          |
| `kraken trades-history [--type TYPE] [--trades] [--offset N] [--consolidate-taker] [--without-count] [--ledgers] [--rebase-multiplier rebased\|base]`                                                    | Trade history                                                                                  |
| `kraken query-trades <TXID...> [--trades] [--rebase-multiplier rebased\|base]`                                                                                                                           | Query specific trades                                                                          |
| `kraken positions [--txid ID] [--show-pnl] [--consolidation market] [--rebase-multiplier rebased\|base]`                                                                                                 | Open positions                                                                                 |
| `kraken ledgers [--asset BTC --type trade] [--asset-class CLASS] [--start TS] [--end TS] [--offset N] [--without-count] [--rebase-multiplier rebased\|base]`                                             | Ledger entries                                                                                 |
| `kraken query-ledgers <ID...> [--trades] [--rebase-multiplier rebased\|base]`                                                                                                                            | Query specific ledger entries                                                                  |
| `kraken volume [--pair BTCUSD] [--rebase-multiplier rebased\|base]`                                                                                                                                      | 30-day volume and raw fee-tier rows                                                            |
| `kraken fees paid [ORDER_ID...]` or `kraken fees paid --start START --end END`                                                                                                                           | Actual ledger fees by currency and maker/taker base volume per order. Bounds are Unix seconds. |
| `kraken fees [PAIR]... [--side S --volume V] [--spend Q] [--price P] [--fee-currency C]`                                                                                                                 | Maker and taker rates, next tier and order cost. A live `--spend` quote requires Query Funds   |
| `kraken export-report --report trades --description "desc" [--format CSV\|TSV] [--fields F] [--starttm TS] [--endtm TS]`                                                                                 | Request export                                                                                 |
| `kraken export-status --report trades`                                                                                                                                                                   | Export status                                                                                  |
| `kraken export-retrieve <ID>`                                                                                                                                                                            | Download export                                                                                |
| `kraken export-delete <ID>`                                                                                                                                                                              | Delete export                                                                                  |

## Trading

| Command                                                                                                                                                 | Description                                                                                          |
| ------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `kraken order buy <PAIR> [VOL] [--spend Q] [--type TYPE] [--price P] [--oflags viqc] [--cl-ord-id ID] [--asset-class tokenized_asset] [--validate] ...` | Buy a base volume or a fee-inclusive quote budget. Live `--spend` uses Query Funds, even to validate |
| `kraken order sell <PAIR> <VOL> [--type TYPE] [--price P] [--cl-ord-id ID] [--asset-class tokenized_asset] [--validate] ...`                            | Sell a base volume. The default limit order requires `--price`                                       |
| `kraken order batch <JSON_FILE> --pair P [--asset-class tokenized_asset] [--deadline DL] [--validate]`                                                  | Batch orders (2-15)                                                                                  |
| `kraken order amend --txid <TXID> [--order-qty Q --limit-price P ...]`                                                                                  | Amend order in-place                                                                                 |
| `kraken order amend --cl-ord-id <ID> [--limit-price P ...]`                                                                                             | Amend by client order ID                                                                             |
| `kraken order edit <TXID> [--price P]`                                                                                                                  | Edit order (cancel+replace)                                                                          |
| `kraken order cancel <TXID...>`                                                                                                                         | Cancel by txid(s)                                                                                    |
| `kraken order cancel --cl-ord-id <ID>`                                                                                                                  | Cancel by client order ID                                                                            |
| `kraken order cancel-batch <TXID...> [--cl-ord-ids ID...]`                                                                                              | Cancel batch (2 to 50 distinct ids)                                                                  |
| `kraken order cancel-all [--yes]`                                                                                                                       | Cancel all                                                                                           |
| `kraken order cancel-after <SECS>`                                                                                                                      | Dead man's switch                                                                                    |

## Funding

| Command                                                                                                                                                        | Description                                                                                                                                                                                                                        |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kraken deposit methods <ASSET> [--asset-class currency\|tokenized_asset] [--rebase-multiplier rebased\|base]`                                                 | Deposit methods                                                                                                                                                                                                                    |
| `kraken deposit addresses <ASSET> <METHOD> [--new] [--asset-class CLASS] [--amount AMT]`                                                                       | Deposit addresses                                                                                                                                                                                                                  |
| `kraken deposit status [--asset A] [--asset-class CLASS] [--method M] [--start TS] [--end TS] [--cursor C] [--limit N] [--rebase-multiplier rebased\|base]`    | Deposit status                                                                                                                                                                                                                     |
| `kraken withdraw <ASSET> <KEY> <AMOUNT> [--asset-class CLASS] [--address ADDR] [--max-fee F] [--rebase-multiplier rebased\|base]`                              | Withdraw funds                                                                                                                                                                                                                     |
| `kraken withdrawal methods [--asset A] [--asset-class CLASS] [--network N] [--rebase-multiplier rebased\|base]`                                                | Withdrawal methods                                                                                                                                                                                                                 |
| `kraken withdrawal addresses [--asset A] [--asset-class CLASS] [--method M] [--key K] [--verified true\|false]`                                                | Withdrawal addresses                                                                                                                                                                                                               |
| `kraken withdrawal info <ASSET> <KEY> <AMOUNT>`                                                                                                                | Withdrawal fee info                                                                                                                                                                                                                |
| `kraken withdrawal status [--asset A] [--asset-class CLASS] [--method M] [--start TS] [--end TS] [--cursor C] [--limit N] [--rebase-multiplier rebased\|base]` | Withdrawal status                                                                                                                                                                                                                  |
| `kraken withdrawal cancel <ASSET> <REFID>`                                                                                                                     | Cancel pending withdrawal                                                                                                                                                                                                          |
| `kraken wallet-transfer <ASSET> <AMT> --from <SOURCE_WALLET> --to <DEST_WALLET>`                                                                               | Move funds from your Spot wallet to your Futures wallet (`--from` and `--to` take wallet names as Kraken spells them: `--from "Spot Wallet" --to "Futures Wallet"`; for account-to-account moves use `kraken subaccount transfer`) |

## Earn

| Command                                                                                                    | Description         |
| ---------------------------------------------------------------------------------------------------------- | ------------------- |
| `kraken earn strategies [--asset ETH] [--lock-type flex bonded...] [--ascending] [--cursor C] [--limit N]` | List strategies     |
| `kraken earn allocate <ID> <AMT>`                                                                          | Allocate funds      |
| `kraken earn deallocate <ID> <AMT>`                                                                        | Deallocate funds    |
| `kraken earn allocate-status <ID>`                                                                         | Allocation status   |
| `kraken earn deallocate-status <ID>`                                                                       | Deallocation status |
| `kraken earn allocations [--ascending] [--converted-asset USD] [--hide-zero-allocations]`                  | Current allocations |

## Subaccounts

| Command                                                                                     | Description               |
| ------------------------------------------------------------------------------------------- | ------------------------- |
| `kraken subaccount create <USERNAME> <EMAIL>`                                               | Create sub account        |
| `kraken subaccount transfer <ASSET> <AMOUNT> --from IIBAN --to IIBAN [--asset-class CLASS]` | Transfer between accounts |

## Futures: public market data

| Command                                                      | Description              |
| ------------------------------------------------------------ | ------------------------ |
| `kraken futures instruments`                                 | All contracts            |
| `kraken futures tickers`                                     | All tickers              |
| `kraken futures ticker <SYMBOL>`                             | Single ticker            |
| `kraken futures orderbook <SYMBOL>`                          | Order book               |
| `kraken futures history <SYMBOL> [--since TS] [--before TS]` | Trade history            |
| `kraken futures feeschedules`                                | Fee schedules            |
| `kraken futures instrument-status [--symbol SYM]`            | Instrument status        |
| `kraken futures historical-funding-rates <SYMBOL>`           | Historical funding rates |

## Futures: trading (private)

| Command                                                                                                                                                                                                                                                     | Description               |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| `kraken futures order buy <SYM> <SIZE> [--type limit] [--price P] [--stop-price SP] [--trigger-signal mark\|index\|last] [--client-order-id ID] [--reduce-only] [--trailing-stop-max-deviation V] [--trailing-stop-deviation-unit percent\|quote_currency]` | Buy futures               |
| `kraken futures order sell <SYM> <SIZE> [--type limit] [--price P] [--stop-price SP] ...`                                                                                                                                                                   | Sell futures              |
| `kraken futures edit-order --order-id ID [--size S] [--price P] [--stop-price SP]`                                                                                                                                                                          | Edit existing order       |
| `kraken futures cancel --order-id ID`                                                                                                                                                                                                                       | Cancel by order ID        |
| `kraken futures cancel --cli-ord-id ID`                                                                                                                                                                                                                     | Cancel by client order ID |
| `kraken futures cancel-all [--symbol SYM] [--yes]`                                                                                                                                                                                                          | Cancel all orders         |
| `kraken futures cancel-after <SECS>`                                                                                                                                                                                                                        | Dead man's switch         |
| `kraken futures batch-order '<JSON>'` or `kraken futures batch-order @file.json`                                                                                                                                                                            | Batch order placement     |

## Futures: account data (private)

| Command                                                                           | Description                          |
| --------------------------------------------------------------------------------- | ------------------------------------ |
| `kraken futures accounts`                                                         | Wallet/account info                  |
| `kraken futures open-orders`                                                      | Open orders                          |
| `kraken futures positions`                                                        | Open positions                       |
| `kraken futures fills [--since TS]`                                               | Recent fills                         |
| `kraken futures leverage [--symbol SYM]`                                          | Leverage preferences                 |
| `kraken futures set-leverage <SYMBOL> [LEVERAGE]`                                 | Set leverage (omit for cross margin) |
| `kraken futures notifications`                                                    | Account notifications                |
| `kraken futures transfers`                                                        | Transfer history                     |
| `kraken futures transfer <AMOUNT> <CURRENCY>`                                     | Transfer between wallets             |
| `kraken futures history-executions [--since TS] [--before TS] [--sort asc\|desc]` | Execution history                    |
| `kraken futures history-orders [--since TS] [--before TS] [--sort asc\|desc]`     | Order history                        |
| `kraken futures history-triggers [--since TS] [--before TS] [--sort asc\|desc]`   | Trigger history                      |
| `kraken futures history-account-log-csv [--since TS] [--before TS]`               | Account log (CSV)                    |
| `kraken futures trading-instruments [--contract-type ...]`                        | Trading instruments (auth)           |
| `kraken futures order-status <ORDER_ID>...`                                       | Query order status (auth)            |
| `kraken futures pnl-preferences`                                                  | Get PnL preferences (auth)           |
| `kraken futures set-pnl-preference <SYMBOL> <PREFERENCE>`                         | Set PnL preference (auth)            |
| `kraken futures unwind-queue`                                                     | Get unwind queue (auth)              |
| `kraken futures assignment-programs`                                              | Assignment programs (auth)           |
| `kraken futures fee-schedule-volumes`                                             | Fee schedule volumes (auth)          |
| `kraken futures subaccounts`                                                      | List subaccounts (auth)              |
| `kraken futures subaccount-status <UID>`                                          | Subaccount trading status (auth)     |
| `kraken futures set-subaccount-status <UID> <ENABLED>`                            | Set subaccount trading status (auth) |
| `kraken futures wallet-transfer <FROM> <TO> <UNIT> <AMOUNT>`                      | Transfer between wallets (auth)      |

## Futures: paper trading (no auth)

The full command table and flags are in
[Futures paper trading](paper-trading.md#futures-paper-trading).

## Futures WebSocket streaming

| Command                                | Description                            |
| -------------------------------------- | -------------------------------------- |
| `kraken futures ws ticker <MARKET...>` | Stream futures tickers (public)        |
| `kraken futures ws trades <MARKET...>` | Stream futures trades (public)         |
| `kraken futures ws book <MARKET...>`   | Stream futures order book (public)     |
| `kraken futures ws fills`              | Stream fills (private, challenge auth) |
| `kraken futures ws open-orders`        | Stream open orders (private)           |
| `kraken futures ws open-positions`     | Stream open positions (private)        |
| `kraken futures ws balances`           | Stream balances and margins (private)  |
| `kraken futures ws notifications`      | Stream notifications (private)         |
| `kraken futures ws account-log`        | Stream account log (private)           |

## WebSocket (streaming and request/response)

| Command                                            | Description                              |
| -------------------------------------------------- | ---------------------------------------- |
| `kraken ws ticker <PAIR...> [--event-trigger bbo]` | Stream tickers                           |
| `kraken ws trades <PAIR...>`                       | Stream trades                            |
| `kraken ws book <PAIR...> [--depth 10]`            | Stream L2 order book                     |
| `kraken ws ohlc <PAIR...> [--interval 1]`          | Stream OHLC candles                      |
| `kraken ws instrument [PAIR...]`                   | Stream instrument metadata               |
| `kraken ws executions`                             | Stream trade executions (auth)           |
| `kraken ws balances`                               | Stream balance updates (auth)            |
| `kraken ws level3 <PAIR...>`                       | Stream L3 order book (auth)              |
| `kraken ws add-order`                              | Place order via WebSocket (auth)         |
| `kraken ws amend-order`                            | Amend order via WebSocket (auth)         |
| `kraken ws cancel-order`                           | Cancel order(s) via WebSocket (auth)     |
| `kraken ws cancel-all`                             | Cancel all orders via WebSocket (auth)   |
| `kraken ws cancel-after <TIMEOUT>`                 | Dead man's switch via WebSocket (auth)   |
| `kraken ws batch-add`                              | Batch add orders via WebSocket (auth)    |
| `kraken ws batch-cancel`                           | Batch cancel orders via WebSocket (auth) |
| `kraken ws ping`                                   | Check the connection with a ping/pong    |

## Market memory (CLI-only; public channels need no auth)

| Command                                                                                  | Description                                                          |
| ---------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| `kraken record --symbols <PAIR...> --channels <CH...> [--tape NAME] [--to duckdb,jsonl]` | Capture live market data into a local tape; Ctrl-C/SIGTERM finalizes |
| `kraken streamd start --symbols <PAIR...> --channels <CH...>`                            | Multi-symbol, multi-channel JSONL stream to stdout                   |

`streamd` also takes the `executions` and `balances` channels, which need API
credentials like the matching `ws` streams, and skips `level3` with a warning.
`record` captures `ticker`, `trade`, `book` and `ohlc` only, and refuses any
other channel. Use `kraken ws level3` for L3 data.

Add `--monitor` to `ws`, `streamd`, or `record` for stderr JSONL health lines
(latency, trade gaps, staleness, heartbeats). See the
[market memory walkthrough](../examples/03-market-memory.md).

`--to` defaults to `jsonl`, which every build has. `--to duckdb` needs a binary
built with the `record-duckdb` feature. The released binaries have it, and a
source build opts in (see [Installation](installation.md)).

## Workspaces, sessions, recipes, extensions and the lab

These command tables are in [Workspaces, sessions, and research](workspaces.md).
The spot paper commands are in
[Paper trading](paper-trading.md#spot-paper-trading).

## Feedback

| Command                                                                                | Description                                                                                                                                                                                 |
| -------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kraken feedback <TYPE> (--input-string STR \| --input-file PATH) [--llm-model MODEL]` | Submit product feedback (`feature-request`, `friction`, or `bug`). Uploads to Kraken over HTTPS. Do not include secrets or PII. [Service groups](mcp.md#service-groups) lists what is sent. |

## Utility

| Command                                        | Description                                     |
| ---------------------------------------------- | ----------------------------------------------- |
| `kraken setup`                                 | Interactive setup wizard                        |
| `kraken-shell`                                 | Interactive REPL                                |
| `kraken auth login/set/show/switch/test/reset` | OAuth browser sign-in and credential management |

## Output and errors

### JSON (`-o json`)

Every request/response command returns one JSON document on stdout.

```bash
kraken ticker BTCUSD -o json
# {"XXBTZUSD":{"ask_price":81401.4,"bid_price":81401.3,"last_price":81401.3,"volume_24h":1371.77,...}}
```

The `ticker` result is keyed by the pair name Kraken returns (`XXBTZUSD` here),
with named fields and numeric values. WebSocket and other streaming commands
emit JSONL (one JSON object per line).

Spot order, account trade, ledger, position, public trade and spread reads
accept `--time-format iso8601` (MCP argument `time_format: "iso8601"`). For
example, `kraken open-orders --time-format iso8601 -o json` adds `opentm_iso`
alongside `opentm`. UTC fields end in `_iso`. Zero sentinels, missing times and
values outside the supported date range have no ISO field. Use the original
cursor to request the next page. In paper and live workspaces, omit the ISO
option on `open-orders` and `trades-history`. Their journal rows already carry
UTC timestamps in `created_at` and `time`, respectively. L3 order book
timestamps are Unix nanoseconds, published as decimal strings over MCP and
integers in CLI JSON.

### Table (`-o table`)

Human-readable tables. This is the default when `-o` is not specified.

```text
┌──────────┬─────────┬─────────┬─────────┬───────────────┬────────────┬───────────┐
│ Pair     ┆ Ask     ┆ Bid     ┆ Last    ┆ Volume (24h)  ┆ High (24h) ┆ Low (24h) │
╞══════════╪═════════╪═════════╪═════════╪═══════════════╪════════════╪═══════════╡
│ XXBTZUSD ┆ 79707.1 ┆ 79707.0 ┆ 79707.0 ┆ 1996.38136702 ┆ 81709.1    ┆ 79614.8   │
└──────────┴─────────┴─────────┴─────────┴───────────────┴────────────┴───────────┘
```

### Error envelopes

With `-o json`, a failure prints a JSON envelope on stdout with a stable `error`
category and exits 1:

```json
{ "error": "auth", "message": "Authentication failed: EAPI:Invalid key" }
```

In table mode, the default, the error is a plain `Error: ...` line on stderr.
Argument and usage errors exit 2, and with `-o json` they also put a
`validation` envelope on stdout.

Route on `error`, not on `message`. The `message` field is human-readable and
not stable.

| Category     | Retryable | Action                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ------------ | --------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `auth`       | No        | Check API key and secret. If the OAuth sign-in key expired, a person runs `kraken auth login` again. If `verify_first` is `true`, an order or cancel may have executed: check its state before any retry.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `rate_limit` | If marked | If `verify_first` is true, the write may have executed. The `suggestion` asks you to check its state and `retryable` is false. Otherwise use `suggestion` and `docs_url` for tier-specific guidance.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `network`    | Yes       | Without `verify_first`, nothing was sent or the call was a read: retry with exponential backoff, max 5 retries. With `"verify_first": true`, a write may already have executed, so check its state before you resend it. Spot orders: wait 2 seconds, then `open-orders` and `closed-orders` matched on the `--cl-ord-id` you sent. A found order reached the exchange: its `status` and `volume_executed` say what it did (`--trades` adds its fill IDs), and one canceled or expired with nothing executed may be placed again with a new `--cl-ord-id`. An order sent without a `--cl-ord-id` (a live workspace refuses one) cannot be told apart from older orders: do not resend it; stop and ask a human to check the real account. Spot cancels: use the identifier-specific lookups listed below. Spot amends: `query-orders <TXID>` shows whether the fields the amend set took. Futures orders: `futures open-orders`, `futures positions`, `futures fills`, `futures history-orders`. Withdrawals and transfers: `withdrawal status`, `ledgers`, `futures transfers`. Earn: compare `amount_allocated.total.native` and `amount_allocated.pending.native` for the same `strategy_id` in `earn allocations` with the values recorded before the call (a missing `pending`, or a strategy that is not listed, counts as zero), and check `ledgers`; a bonded deallocation can leave these unchanged until unbonding ends, so also record the entries in `amount_allocated.unbonding.allocations` and `amount_allocated.exit_queue.allocations` before the call: a new entry for the amount means it landed (amounts are decimal strings: compare them as numbers); `earn allocate-status` and `earn deallocate-status` only say whether a known move is still pending. Resend only if the write is absent everywhere |
| `validation` | No        | Fix input parameters                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `api`        | If marked | If `verify_first` is true, check the write’s state as described under `network` before resending. For a read with `retryable: true`, follow its backoff suggestion. For `non_ecp`, stop and show the message to the user. Do not retry the order or change its pair. For `margin_pool_unavailable`, wait before sending the same order again. For other recognized codes, follow the matching section in `kraken-error-recovery` using the returned facts. For an unclassified refusal, correct the request and do not resend it unchanged.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `config`     | No        | Check config file or env vars                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `websocket`  | Yes       | Spot streams reconnect with backoff, up to 12 times in a row without a stable session, then stop with this error (`auth` if the key was rejected or the sign-in key expired, `rate_limit` if the token mint was throttled). `futures ws` stops after 12 failed reconnects in a row. `ws` order methods: if the envelope has `"verify_first": true`, look an add up as for `network` spot orders, and check a cancel's or amend's target orders in `open-orders` and `closed-orders`, before resubmitting; `ws cancel-after` only resets its timer and can be sent again                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `io`         | No        | Check file paths and permissions                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `timeout`    | Yes       | An operation ran past its time budget (`session stop`, a WebSocket token request, browser sign-in). Re-run; if `session stop` keeps timing out, check `kraken session show`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `parse`      | No        | Log raw response, possible API maintenance                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |

A `futures ws` reconnect counts as failed unless the new connection stays up for
30 seconds.

After an uncertain Spot cancel, use `query-orders <TXID>` for an exchange order
ID. For a client order ID, use both `open-orders` and `closed-orders` with
`--cl-ord-id <ID>`. For a numeric userref, use both with `--userref <N>` and
check the `status` of every matching order.

Full error catalog with envelopes and backoff strategies:
[agents/error-catalog.json](../agents/error-catalog.json).

<details>
<summary>Logging: -v, --log-format, RUST_LOG</summary>

Diagnostics go through `tracing` to stderr only, so stdout stays the pure result
and JSON channel. Logging is off by default except warnings, errors and the
`kraken::real_money`, `kraken::handoff` and `kraken::release` notices, so the
`2>/dev/null` pattern is unaffected. The CLI never logs secrets or credentials,
and private API response bodies are left out even at trace level. `kraken-mcp`
also writes one `mcp_audit` JSONL line per tool call to stderr. The line records
the argument names and the values of order and transfer fields (amounts, prices,
pairs, addresses), never credentials, and `RUST_LOG` does not silence it. MCP
clients often keep server stderr in their own log files.

Format: logs are structured JSON (JSONL, one object per line) by default, so
machines can parse them out of the box. A human-readable format is opt-in:

```bash
kraken balance -o json -v 2>/dev/null | jq .   # result on stdout; logs (JSON) on stderr
kraken balance -v --log-format pretty           # human-readable logs instead
export KRAKEN_LOG_FORMAT=pretty                 # ...or via env (e.g. a dev shell profile)
```

`--log-format` accepts `json` (default), `pretty`, or `compact`, and is
independent of `-o`/`--output` (which formats the command result on stdout).

Level: `RUST_LOG` (the standard `tracing` filter) controls it and wins whenever
it is set, except that it cannot silence the `kraken::real_money`,
`kraken::handoff` and `kraken::release` notices. With `RUST_LOG` unset,
`-v`/`--verbose` is a shortcut for debug-level kraken-cli logs:

```bash
kraken balance -v                                  # kraken-cli at debug, dependencies at warn
RUST_LOG=warn,kraken=debug kraken balance          # same, explicit
RUST_LOG=kraken_rest=trace kraken ticker BTCUSD   # HTTP request/response detail
```

Note: a bare `RUST_LOG=debug` enables debug for _every_ crate (including
dependencies like `tungstenite`); scope it to `kraken`, which matches every
`kraken_*` crate, or just use `-v` for our diagnostics alone.

</details>
