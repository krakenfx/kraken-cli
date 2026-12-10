# Changelog

<!-- markdownlint-configure-file { "MD024": { "siblings_only": true } } -->

User-visible changes are recorded here. kraken-cli follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] - 2026-12-10

- `--asset-class currency` works on `pairs`, `ohlc`, `orderbook`, `trades` and
  `spreads`, and on order commands that read a pair's minimums. Kraken refuses
  the class by name on its pair endpoints (`EGeneral:Invalid arguments`), so the
  CLI now asks for currency pairs without one. An order in a paper workspace
  accepts `--asset-class currency` too, as a live order does.

- `pairs` keys every pair by Kraken's display name, so `DOGE/USD` replaces
  `XDG/USD`, which `ticker` and the streams refuse. Keys under
  `--info fees|leverage|margin` match the default view (`BTC/USD`, not
  `XXBTZUSD`), and retail pairs print as `BTC/USD:BTNL`. Every command now names
  the asset `DOGE`, Kraken's display code, where it said `XDG`: balances and
  ledgers print `DOGE`, `fees DOGE/USD` finds its rate, and a resting `DOGE/USD`
  paper order fills. `fees` and the order commands still read `XDG/USD` as
  `DOGE/USD`; `ticker` and the streams take only `DOGE/USD`. A paper workspace,
  session, recipe or allow-list saved with `XDG` reads as `DOGE`.

- `withdrawal status` and `deposit status` no longer fail on a record without
  `txid` or with `info: null`. That record omits the field.

- `closed-orders --without-count` and `trades-history --without-count` omit
  `count`, as `ledgers` already did. Kraken answers these with `count: 0`, which
  read as a total of zero. In a paper workspace,
  `trades-history --without-count` is accepted instead of refused as `--start`;
  its history has no `count`.

- `ws` commands given `--req-id` print each one-shot reply as Kraken frames it,
  with `method`, `result`, `req_id`, `time_in` and `time_out`:
  `ws ping --req-id 5` prints `{"method":"pong","req_id":5,…}`. Stream commands
  also print each granted subscribe acknowledgement that echoes the ID, with
  `result` trimmed to `symbol` and `warnings`. Without `--req-id`, output is
  unchanged.

- The command reference and `ticker --all` help explain keys that end in
  `:BTNL`: Bitnomial markets with their own order book, listed by `pairs` as
  `BTC/USD:BTNL`.

- The README is a short index: install, agent setup, a three-step quick start,
  what you can trade and the command groups. Its reference sections moved to
  pages under `guides/`: installation, quick start, authentication, paper
  trading, AI agents, MCP server, workspaces, commands and troubleshooting.
  `llms.txt` links each page.

- The Spot stop-loss and take-profit guide uses a conditional close and explains
  how a resting exit reserves the base asset.

- The tool catalog and MCP discovery publish the `kraken_fees` output schema for
  fee reports, paper spend quotes and structured errors.

- Open, closed and queried Spot orders expose `order_id` and `order_type`. Their
  tables append a seventh column, `Type`. Open Futures, Spot paper and Futures
  paper orders also expose both fields. Futures paper order status includes
  `order_type`. Existing venue and simulator keys remain available.

- Spot edits return the replacement's `order_id`. Spot amendments, individual
  cancellations and batch placement rows report an exchange order ID when
  available. Futures edits, cancellations, batch rows and order status rows
  expose the ID when known. The tool catalog and MCP discovery publish output
  schemas for 27 order tools. A failure on one of these order tools omits
  `structuredContent`. MCP clients must parse the error envelope, including
  `verify_first`, from `content[0].text`.

- A Spot edit now accepts numeric and text `olduserref` and `newuserref` values.
  Previously, a numeric reference could cause a parse error after Kraken had
  already replaced the order.

- The Spot `order cancel` receipt now reports Kraken's total in `count` and
  includes `pending` when Kraken supplies it. A user reference can match several
  orders. Only individually confirmed exchange IDs appear in `cancelled`. A
  count-only acknowledgement omits the singular `order_id`. In a partial
  failure, count-only acknowledgements add the venue total and any reported
  `pending` to the error envelope. A pending cancellation sets `verify_first` on
  that error. For `order cancel`, zero matches and pending acknowledgements
  leave the mirrored order open. A completed account-wide `order cancel-all`
  checks locally open orders even when Kraken reports zero cancellations. It
  records confirmed zero-fill cancellations and releases reservations for
  terminal orders with fills, even outside a session. A session records its
  fills under their venue trade IDs.

- Under `-o json`, stdout and stderr merged are JSON lines. The real-money
  warning on every command that reaches the real account, the live workspace
  briefing and the `recipe run --real-account` caveats are `kraken::real_money`
  log events. The `recipe run` and `playground` driver handoffs are
  `kraken::handoff` events, the weekly update notice of `kraken` and
  `kraken-shell` is a `kraken::release` event, and the global paper account note
  is a warning log event. The three `kraken::` targets follow the configured log
  format (JSON by default), and `RUST_LOG` cannot silence them. When a URL
  override points the Spot or Futures account at a host that is not one of
  Kraken's API hosts, the warning names that host in `custom_host` and says it
  may be real money, instead of calling it the real Kraken account. Live
  responses from `order cancel` and `order cancel-all` include `mode: "live"`.

- Spot order, trade, position, ledger and spread reads accept
  `--time-format iso8601` to include UTC fields beside their Unix timestamps.
  The original values and paging cursors are preserved. The Spot order row
  schema now lists `opentm`, `closetm`, `starttm`, `expiretm` and their optional
  `*_iso` fields. The L3 order book MCP tool declares an output schema with
  nanosecond timestamps as decimal strings. On failure, read the error envelope
  from `content[0].text`. The tool omits `structuredContent` on errors.

- Spot margin orders rejected with `EOrder:Reduce only:Non-ECP` now return
  `code: non_ecp`. Agents should stop retrying the order and show the guidance
  to the user. Eligible US retail clients can unlock margin in Kraken Pro and,
  once approved, list exact retail pair names with
  `kraken pairs --execution-venue bitnomial_exchange` or the `kraken_pairs` MCP
  tool.

- Spot fee quotes, `--spend`, order minimums and paper orders use the retail
  market for pairs such as `XBTUSD:BTNL`. Workspace allowlists show this pair as
  `BTC/USD:BTNL`. To allow both retail and international BTC/USD orders, list
  both `BTC/USD:BTNL` and `BTC/USD`. Live Spot orders, batches, amends and edits
  accept `BTC/USD:BTNL` and `BTCUSD:BTNL` and send `XBTUSD:BTNL` to Kraken.

- `balance`, `workspace balance` and `paper balance` take `--hide-zero` (MCP
  `hide_zero`) to omit exactly zero balances. Dust and funds reserved for orders
  remain visible.

- The CLI reports a newer release on stderr using a weekly background check.
  Disable the check with `--no-update-check` or
  `[settings] update_check = false`. Shipped skills carry their CLI release.
  Pass that stamp to `whats-new` to find out whether the active skill needs a
  refresh, including offline.

- `kraken whats-new` and the default read-only MCP tool `kraken_whats_new` show
  the installed and latest CLI versions, the upgrade command, and notes and
  links from published GitHub Releases newer than the installed CLI. The report
  includes commands, order types and markets explicitly listed in the notes, and
  active fee promotions with published terms and UTC dates. An offline lookup
  still reports the installed version.

- `kraken fees paid` and the read-only `kraken_fees_paid` tool report actual
  Spot fees by order ID or time range. Each order shows its maker and taker base
  volume. Totals use the currency and amount of each linked ledger entry.

- Futures paper trailing stops take the live inputs. The anchor starts at the
  `--trigger-signal` price, last by default, and the deviation unit defaults to
  percent. `--price` and `--stop-price` are refused with a `validation` error at
  placement and on `edit-order`, as live Kraken refuses them; paper used to
  require `--stop-price` as the anchor. `stop_price` in `orders` and
  `order-status` is the price the stop fires at, and moves as the anchor trails.
  An unknown `--trailing-stop-deviation-unit` is a usage error (exit 2). A sell
  trailing stop saved by 0.4.x or 0.5.x whose deviation leaves no positive stop
  price is cancelled on load and recorded as `order_cancelled` in `history`.

- A percent trailing-stop deviation outside 0.1 to 50 is refused with a
  `validation` error before it is placed, as live Kraken refuses it. This covers
  Futures paper orders and batch rows, live `futures order buy` and `sell`, and
  the send and edit rows of a live `futures batch-order`. Quote-currency
  deviations are unchanged. A paper trailing stop saved by 0.4.x or 0.5.x with a
  percent deviation outside that range is cancelled on load and recorded as
  `order_cancelled` in `history`.

- Paper workspaces can copy a Spot pair’s current account fees at creation or
  reset with `--fee-rates-from BTC/USD`. This signs a `TradeVolume` read and
  requires a Spot key with Query Funds. The catalog now marks `paper init`,
  `paper reset` and `workspace reset` as `spot_when_live` instead of `none`. The
  receipt identifies the pair and the time the rates were read.

- `kraken fees` and `kraken_fees` return perpetual fee rates and the next tier
  alongside spot pairs. For example, `kraken fees BTC/USD PF_XBTUSD` returns
  both in the requested order.

- Spot buys accept a fee-inclusive quote-currency budget with `--spend`. Preview
  the base quantity, fee and total with `kraken fees BTC/EUR --spend 50` or the
  read-only `kraken_fees` tool. In paper, a preview without `--price` includes
  market slippage. The default limit buy uses the unadjusted ask. To preview a
  limit buy, give both commands the same `--price`. Live spend quotes and buys
  require Query Funds for fee rates. A missing permission returns `auth` before
  submission. Market prices can move before a fill. A budget below the trading
  minimum returns `validation` with code `spend_below_minimum`, the `pair`,
  `ordermin`, `lot_decimals` and, when listed, `costmin`.

- Live `futures batch-order` accepts an instruction array or a `batchOrder`
  object, inline or from an `@path` file. An empty batch returns `validation`
  before anything is signed, live and on paper. A batch file may start with a
  UTF-8 byte order mark.

- An input file (`@path` on `futures batch-order` and
  `futures paper batch-order`, the `order batch` file) is capped at 1 MiB. The
  CLI and the shell report a decode error in one in full. `kraken-mcp` never
  echoes a value from the file: it names the kind of fault and its line and
  column, and a futures paper row names its row number and, for an invalid
  value, the field.

- Spot REST and WebSocket errors now account for every reason the exchange
  returns. When `verify_first` is true, check the original write before any
  retry. A rate-limit `suggestion` then asks for that state check. When a read
  returns `retryable: true`, retry it with backoff. Rust WebSocket callers can
  use `Error::is_verify_first()` for the same check.

### Upgrading from 0.5.1

- `kraken-mcp` reads a local file a tool call names only when started with
  `--allow-local-files`, and then only a regular file. Without the flag, `@path`
  on the futures batch tools and the `kraken_order_batch` file return
  `validation`. Pass the futures batches inline, or add the flag to the server's
  arguments; `kraken_order_batch` has no inline form, so it needs the flag.

- New paper accounts require an explicit fee choice. Spot accepts one flat rate,
  both maker and taker rates, or `--fee-rates-from <PAIR>`. Futures requires
  `--fee-rate`. Reset keeps an existing account’s rates. Before a first
  playground or paper recipe run, initialize its named workspace.

- JSON output shows the exact digits of a number. 0.5.1 rounded each number
  through floating point. Now `60000.0` is `60000`, `1e-08` is `0.00000001`, and
  a price keeps the places Kraken sent (`81401.40000`). A value that 0.5.1
  rounded can show a different last digit. A calculated value can show trailing
  zeros (`-13.00000`). Table cells show the same digits as the JSON.
- A DuckDB tape replays a number in the form a float prints it, as Kraken sends
  it: a recorded `1.00` replays as `1.0`. A JSONL tape replays the digits it
  recorded.
- A 0.5.x experiment with a threshold smaller than 0.00001 no longer matches its
  frozen hash, so `lab show`, `lab compare`, `lab score --judge` and `lab next`
  refuse it. Freeze it again under a new name. In the other direction, 0.5.x
  refuses an experiment frozen by this version whenever it serializes a
  threshold differently. Examples include whole numbers (`5`), trailing zeros
  (`1.50`), values smaller than `0.00001`, and values rounded by floating point.
- A new paper workspace uses the maker and taker rates chosen at creation. A
  0.5.x workspace keeps its one rate for both roles, with no migration, and its
  fills replay to the same balances. A limit buy the book crosses when placed
  now needs funds for the taker fill, not only the maker hold, or it is refused.
  `workspace create`, `workspace show` and `paper status` JSON carry
  `maker_fee_rate` and `taker_fee_rate` instead of `fee_rate`; in `paper status`
  the rates, `slippage_rate` included, are now strings.
- Once this build writes to a journal, 0.5.x refuses it ("upgrade kraken"):
  paper and live workspaces, and the real account's journal at the config root.
  After a reset with new terms or a promote, 0.5.x also refuses the workspace's
  `workspace.json`. Copy the whole `<config-dir>` before you upgrade if you may
  downgrade.
- `kraken auth test` exits with `auth` when Kraken rejects a Futures key from
  the environment or `config.toml`, even if the Spot key works. The message then
  contains "Futures API key".
- `kraken_feedback` over MCP no longer takes `input_file`, so a model cannot
  upload a local file it names. Pass the text as `input_string`; the CLI keeps
  `--input-file`.
- Spot `ws`, `record`, `streamd` and `session start` streams stop after 12
  reconnects in a row without a stable 60 s session (about 3 minutes) instead of
  retrying forever, so a revoked key is no longer re-minted until Kraken locks
  it out. They exit with `websocket` (retryable), `auth` for a rejected or
  expired key, or `rate_limit` for a throttled token mint. Run an unattended
  recorder under a supervisor. A live session that gave up ends aborted. Outside
  a lab plan, `kraken session stop` seals it at the stop time; in a lab plan,
  start a fresh run instead.

- Futures paper stores its account in a new format that keeps money exact
  instead of rounding it through floating point. A state file written by 0.4.x
  or 0.5.x is carried over on first use, open orders and positions included.
  That also recovers a 0.4.x file that 0.5.x refused (`unknown variant`), and
  drops a leverage preference whose key is not a perpetual (`PF_XBT-USD`), since
  no order can use it. A file neither can read gets a `parse` error that names
  the value it could not read and points to
  `kraken futures paper reset --fee-rate <rate>` to replace the unreadable
  account.
- The first futures paper command after the upgrade rewrites
  `futures_state.json`, and 0.5.x cannot read it after that: copy
  `<config-dir>/paper/futures_state.json` before you upgrade if you may
  downgrade. The file now records its format, so a file from a later build gets
  a `config` error that says so, instead of a damaged-file `parse` error.
- A resting spot paper buy no longer fills when the live ticker quotes an ask
  of 0. 0.5.1 filled it at its limit price; now it stays open until a real ask
  crosses it.
- `paper status`, `workspace status`, `workspace report` and `session show`
  report a holding whose live bid is 0 as unmarked, with
  `valuation_complete: false`, instead of valuing it at 0. `session start` then
  records `opening_complete: false`.
- Inside a workspace, every dangerous command that signs against the real
  account is refused. That now includes `futures set-leverage` and
  `futures set-pnl-preference`, which used to reach the real Futures account
  from a paper workspace, and `export-delete`, `export-retrieve`,
  `subaccount create`, `export-report` and `deposit addresses`, a lookup without
  `--new` included. Unset `KRAKEN_WORKSPACE` to run them on the account.
- Every command that moves money on the real account prints
  `live: this goes to the real Kraken account` on stderr, once, before any
  confirmation prompt. That now includes
  `order amend/edit/batch/cancel-batch/ cancel-after`, every `ws` order method,
  every futures trading and transfer verb, `withdraw`, `withdrawal cancel`,
  `wallet-transfer`, `subaccount create/transfer`, `earn allocate/deallocate`,
  `export-delete/retrieve`, `export-report` and `deposit addresses`. A
  `--validate` order prints none, and nothing prints in a paper workspace.
- Inside a workspace, `balance --rebase-multiplier` is refused with
  `validation`, like the venue-only flags of `open-orders` and `trades-history`,
  instead of being ignored.
- `futures paper history` and `futures paper leverage` now run inside a
  workspace, like the other futures paper reads.
- A hidden global `--feedback-endpoint` flag sets the URL that `kraken feedback`
  uploads to. It wins over `KRAKEN_FEEDBACK_ENDPOINT`.
- A URL override that names the feedback service (`cli-feedback.kraken.com`) is
  refused as an API, WebSocket or futures URL, so a signed request can no longer
  go there. A URL override that carries a user name or password is refused, also
  with `KRAKEN_DANGER_ALLOW_ANY_URL_HOST` set.
- In `kraken-shell`, a line keeps every setting the shell was started with
  unless the line types it again. An exported `KRAKEN_SPOT_URL`, `KRAKEN_OTP`,
  `KRAKEN_API_KEY` or other env var no longer overrides the shell's own flag on
  each line.
- `kraken --monitor playground` and `kraken --monitor recipe run` now monitor
  the session they start, as `--monitor` does elsewhere.
- `session stop` on the real account or a live workspace says whether Kraken
  confirmed the ledger it closed on: `summary.reconciled`, and a
  `Reconciled | no — venue unconfirmed` table row when it did not. A live
  workspace's stop dropped an unconfirmed sync silently before. An unreachable
  venue still never blocks the stop.
- `session stop` on the real account no longer adds Kraken fills from up to a
  second outside the session window. Kraken bounds its trade history in whole
  seconds, so the fills are now cut to the window's exact start and stop.
- `kraken feedback` names the client as every other request does:
  `X-Kraken-Client-Version` replaces `X-Kraken-Cli-Version`, and
  `X-Kraken-Client` and `X-Kraken-Agent-Client` join the instance ID. It also
  follows `--danger-accept-invalid-certs`, like every other connection.
- A failed run in `lab compare` and an error row in `workspace report` show the
  same category as the command's own error envelope; a rejected or damaged
  recording read as `io` there before.
- A `kraken ws` batch summary led by a rate-limit refusal carries its
  `docs_url`. If all outcomes are known, it retains the limit's `suggestion` and
  `retryable`. If a row may have executed, `verify_first` is true, `retryable`
  is false and `suggestion` asks for a state check before any retry.
- `kraken futures ws` streams like `kraken ws`. `-o table` prints one line per
  frame (`feed: <feed> | data: <frame JSON>`); `-o json` is unchanged. A closed
  stdout ends the stream with an `io` error, so `… | head -1` exits. Ctrl-C,
  SIGTERM and SIGHUP stop it at any point, also while it waits to reconnect. A
  host that accepts the connection but never completes the handshake fails that
  attempt after 10 s instead of hanging. The third reconnect in a row waits 4 s
  instead of 5 s, and `KRAKEN_WS_RECONNECT_BASE_MS` also sets the first futures
  delay. A frame that is not JSON is logged and counted in the closing summary.
- A replayed session (`session start --from tape:…`) re-records an OHLC candle
  that lacks the deprecated `timestamp` on the session clock: its
  `interval_begin` is rewritten like every other event stamp, so a leading
  candle no longer lands before the session window. A replayed stamp that does
  not parse logs a warning instead of being kept silently.
- The handshake of an authenticated WebSocket (Spot `auth` and `l3`, Futures
  private feeds) names the workspace mode like a signed REST request does.
- Paper quotes and live market-buy pricing refuse a pair that Kraken's currency
  market does not list (an xStock, a forex-only pair or a misspelling) with a
  `validation` error that says so, instead of Kraken's raw
  `EQuery:Unknown asset pair` as an `api` error.
- `kraken lab compare` with one session shows its workspace, scope and paper era
  as footer lines, as it already did with two or more, instead of as rows of the
  comparison table.
- `kraken auth test` prefixes every failure of its Futures step with
  `Futures check:`, not only auth and rate-limit failures.
- `kraken-shell` passes an empty quoted argument (`''` or `""`) to the command,
  as a one-shot run does. It was dropped before, so the arguments after it moved
  one place left.
- `kraken-shell` keeps a typed credential out of its history: the value of
  `--api-key`, `--api-secret`, `--otp` and their spot and futures forms is
  stored as `***`, and the history file is owner-only before anything is written
  to it. Delete `<config-dir>/history` if an earlier version stored a key there.
- `kraken-shell` refuses a line with an unclosed quote or a trailing backslash
  (`error: unclosed double quote`) instead of running it as if the quote closed
  at the end of the line. A refused line runs nothing and stays out of the
  history, and so does a line the command parser rejects: a key typed out of
  place (`--api-key --api-secret KEY`) is never stored. On a line it does store,
  a word after a credential flag is `***` even when it starts with `-`, and then
  so is the word after it. Under `-o json` both refusals print a `validation`
  envelope on stdout, as `kraken` does.
- `kraken-shell` reads a backslash inside double quotes as a POSIX shell does:
  it escapes only `"`, `\`, `$` and `` ` ``, so `"C:\Users"` keeps its
  backslash.
- The catalog adds a new `credentials` value, `spot_when_live`. Commands with
  this value sign with the Spot key only when they reach the real account. It
  replaces `none` for `workspace create`, `workspace show`, `workspace status`,
  `workspace balance`, `workspace promote`, `workspace report`,
  `workspace reset`, `paper init`, `paper reset`, `paper balance`,
  `paper status`, `session start`, `session stop` and `recipe run`. A paper
  workspace needs no key for these commands unless it copies account fees with
  `--fee-rates-from` or goes live.
- `pairs --info`, `earn strategies --lock-type`, and `--asset-class` on
  `order buy`, `order sell`, `order batch` and `subaccount transfer` take only
  the values `--help` and the tool schema list. Another value is a usage error
  that lists them: exit 2, a `validation` envelope with `-o json`, and an
  invalid-arguments refusal over MCP. Before, `--info` and `--lock-type` failed
  with exit 1, and any order or transfer asset class went to Kraken as typed.
- These values are now checked before anything is sent, and a wrong one is a
  usage error (exit 2): `ohlc --interval` takes only Kraken's intervals (1, 5,
  15, 30, 60, 240, 1440, 10080, 21600), `ohlc --since` only an integer
  timestamp, `orderbook --count` only 1 to 500, `ledgers --type` only Kraken's
  ledger types, `deposit addresses --amount` only the amount format (`0.1`, not
  `.1`), and `query-orders` needs at least one transaction ID.
- `lab new --min-return-pct` and `--max-drawdown-pct` accept only plain numbers
  with an optional `-`. They refuse `0_01`, `.5`, `1e-2`, `1e2` and `+0`. The
  published schema allowed an exponent (`1e2`) before and now does not.
- `playground --template` accepts only the shipped `recipe-playground-*`
  templates. An unknown template is refused before a session starts.
- `ws add-order --order-userref` and `order_userref` in `ws batch-add` accept
  only 0 to 2147483647, the range Kraken's WebSocket API takes. A negative or
  larger `--order-userref` is a usage error (exit 2) that names the range, also
  when given as `--order-userref -9`. In `ws batch-add` it is a `validation`
  error (exit 1) that names the range, like any other refused `--orders` JSON.
  `--userref` on REST commands stays signed.
- A futures order that Kraken refuses now exits 1, also an IOC or FOK order that
  could not fill (`iocWouldNotExecute`). A script that read exit 0 and checked
  `status` must read the `api` error instead.
- `auth reset` asks for confirmation before it deletes the stored keys. Use
  `--yes` to skip the question. Without a terminal and without `--yes`, it
  refuses.
- In a live workspace, a command that has no workspace equivalent says that it
  is not available in a live workspace and tells you to unset
  `KRAKEN_WORKSPACE`. It no longer tells you to promote the workspace.
- A negative relative price (`--price -5%`, `--price2 -10`, `--limit-price -2%`)
  and a negative `--userref` are read as values, not as flags.
- The `wallet-transfer` example and help use Kraken's wallet names:
  `--from "Spot Wallet" --to "Futures Wallet"`. `Spot` and `Futures` alone are
  refused by Kraken.
- `record --help` and `session start --help` list only the channels the two
  commands can record (ticker, trade, book and ohlc) and describe `--snapshot`
  and the channel options for those only. The executions and balances options
  still parse but are no longer listed.
- `order cancel -7` reads a negative userref as an id, not as a flag. Kraken's
  `CancelOrder` matches only a positive userref, so cancel orders with a
  negative userref with `order cancel-batch`.

### Fees

- New `kraken fees [PAIR]...` and MCP tool `kraken_fees`, read-only and in the
  default services: the account's maker and taker rate per pair as percent
  strings, each pair named as given, and the next fee tier with the distance on
  each threshold (30-day spot volume, 30-day futures volume, assets on
  platform). Without a pair it returns the 30-day volume and the tier inputs. It
  covers spot pairs and xStocks; a negative maker rate is a rebate.
- `kraken fees PAIR --side buy|sell --volume V [--price P] [--fee-currency base|quote]`
  adds a `cost` block: the fee and total as maker and as taker, the fee
  currency, and the likely role from the current book. The fee and total are
  what Kraken's ledger books for one fill, in each currency's own decimals.
  Without `--price` it prices at the best ask or bid. A live
  `order buy|sell --validate` of a spot market order, or a limit at an absolute
  price, returns the same block, since Kraken's validate reply has no fee;
  margin, `viqc`, stop, trailing and forex orders get none. When a read fails,
  the receipt keeps Kraken's verdict and names the read's error in
  `cost_unavailable`. The cost reads need the key's Query Funds permission;
  without it a validate carries `cost_unavailable: "auth"`.
- `futures feeschedules` and `futures fee-schedule-volumes` say that Kraken
  deprecated their endpoints and that their values are not fee rates.
- `kraken fees XBT/USD` returns the rates of BTC/USD under the name as typed:
  Kraken's fee endpoint refuses legacy legs such as `XBT`, so the CLI sends
  their modern form.
- `kraken fees --side` refuses a zero volume or price before any read.
- The refusal of a half-described `kraken fees` order names the side and the
  volume without CLI flags, so it reads the same over MCP.
- Spot paper charges a maker and a taker rate. A resting limit order pays the
  maker rate, and holds back its cost plus the maker fee; a market order, or a
  limit order that crosses the book when placed, pays the taker rate.
  `workspace create`, `workspace reset`, `paper init` and `paper reset` take
  `--maker-fee-rate` and `--taker-fee-rate`; `--fee-rate` sets both, and giving
  it with either is a usage error (exit 2), refused before anything is read.
  `explain pnl` names both rates and prices a missed resting limit at the maker
  rate.

### Replay and lab

- A replay session values its opening from the replayed tape, as it values its
  close, and the start sends no request to Kraken. The opening reads the frames
  at the tape's start and the snapshots Kraken sends when it subscribes each
  symbol, so a multi-symbol tape whose `ticker`, `trade` or `ohlc` channel sent
  subscribe snapshots opens priced; a `book` snapshot prices nothing. A symbol
  first priced by a later update or by a reconnect's snapshot (for example on a
  `trades,book` tape recorded without `--snapshot true`) stays unpriced, and the
  opening is incomplete. A position carried into a replay of a flat tape no
  longer shows a profit or loss.
- `lab score` gives no `metrics.return_pct` when the session's opening could not
  price every holding, so a `min_return_pct` check fails. `lab score` and
  `explain pnl` add a caveat that says so.
- In a paper workspace, `session stop` refuses an aborted session started with
  `--experiment`, with a `validation` error, so a crashed run no longer fills a
  slot in its lab plan. On the real account or a live workspace it still stops
  the session, because the stop reconciles the venue's fills into the journal;
  there a crashed run can still fill its slot, as before. Outside an experiment
  it still seals the session.
- In `lab compare`, a session that is still recording or was aborted gets the
  message `lab score` gives, instead of an `io` error or advice to stop an
  aborted session.

### API keys

- `kraken auth test` also checks a Futures key when one is set, so a wrong or
  ineligible key fails there instead of on the first futures order. The JSON
  gains `futures_source`. Without a Futures key, or with `--api-key` and
  `--api-secret` (one pair, so Spot only), nothing changes.
- `kraken setup` says where a Futures key comes from, and that Kraken Futures
  shows the key page only to eligible accounts, before asking for one.

### Orders

A valid order, batch or cancel goes out exactly as before. These are the edge
cases:

- An order under the pair's minimum returns `code: "order_below_minimum"` in its
  `api` envelope, with the pair's `ordermin`, `costmin` and `lot_decimals` from
  Kraken's `AssetPairs`, also in table output. `error` and `message` do not
  change. `order buy` and `order sell` add the limits; if the CLI cannot read
  them, and on every other order command, the envelope has the code only. A
  minimum refusal that arrives with an HTTP 5xx status no longer carries
  `verify_first`: Kraken named the refusal, so no order exists. The error
  catalog documents the `code` field.
- On `order buy`, `order sell` and `order batch`, a trailing stop whose offset
  starts with `-` or is an absolute price is refused before it is sent, with
  `code: "trailing_offset_sign"` in a `validation` envelope. Before, a `-5%`
  offset reached Kraken, which answered only "Invalid price". The message says
  that the offset is a distance from the market price, not a stop price, and
  gives the fix: `+5%` on buy and on sell. The `--price` help, and the MCP tool
  description, say so too.
- A spot margin order that Kraken refuses for margin says which margin:
  `code: "margin_pool_unavailable"` when Kraken's margin pool has no funds (the
  message says that the account is not the cause and to retry later), and
  `code: "insufficient_margin"` when the account's free margin does not cover
  the order. On `order buy` and `order sell`, the second code comes with
  `required`, `available` and their `asset`, except for a `viqc` order, a volume
  of 0 that closes a margin position, and an order type other than market or an
  absolute-price limit: the CLI cannot compute those, so they get the code
  alone.
- An amount such as `0_01` gets a `validation` error instead of reaching Kraken
  as 1. An amount is digits with an optional fraction: a sign, `_`, an exponent
  (`1e-2`) or more than 28 significant digits is refused. This covers spot,
  paper and futures volumes, sizes, prices and leverage, withdrawal, transfer
  and Earn amounts, `ws add-order` and `ws amend-order` quantities,
  `order batch` and `futures batch-order` files, and the `--capital`,
  `--balance`, `--fee-rate` and `--slippage-rate` flags.
- An amount needs a whole part, so write `0.5`, not `.5`. The DCA, TWAP and
  rebalance skills print `bc` results through `printf` for the leading zero.
- MCP amount arguments are strings, such as `"capital": "10000"`. `order batch`
  files write amounts as strings too; `futures batch-order` still takes Kraken
  Futures' numbers.
- A price is absolute (`50000`) or relative to the last trade: `+10` or `-10`,
  `+1.5%` or `-2%`. `#5`, an unsigned `2%` and a zero offset are refused.
  `ws add-order` and `ws amend-order` take the same forms and send the matching
  `price_type`.
- `--trigger-price-type` is gone: write the trigger as `+N%` or `+N`.
- Every order is checked before anything is sent, on paper, in a live workspace
  and on the whole account: a market order refuses `--price`, `--displayvol` is
  for an iceberg only and an iceberg needs it, `--price2` is for the two-price
  types only and they need it, on the `--close-*` leg too, `--trigger` is for
  triggered types only, `--reduce-only` needs `--leverage` above 1, FOK needs a
  limit-priced type, and a volume of 0 needs `--leverage`, to close a margin
  position. Kraken dropped the values it ignores, yet the receipt showed the
  price. A paper workspace, `paper buy` and `paper sell` refuse a market order's
  `--price` with no request sent.
- `ws add-order` refuses `--limit-price` on a market order, `--trigger-price` on
  a type with no trigger, and `--display-qty` off an iceberg, which needs one.
- Spot `--leverage` is a whole number, `--cl-ord-id` must be a UUID, 32 hex
  digits, or up to 18 letters, digits, `_` and `-`, and `--close-ordertype` no
  longer offers iceberg.
- `order batch` takes its one pair from `--pair`, which is now required, and
  refuses an order that names a `pair` of its own. Kraken places a batch on one
  pair, so an ETHUSD sell in an XBTUSD batch went out as a BTC sell. Each of the
  2 to 15 orders is checked as above and may not set both `userref` and
  `cl_ord_id`. Its `leverage` is Kraken's `"2"` or the number `2`.
- `order cancel OAAA,OBBB` cancels both, one `CancelOrder` each. Before, Kraken
  got one unknown id.
- `order cancel-batch` cancels again. Since 0.5.0 it wrapped each id in an
  object, and Kraken refused every batch with `EOrder:Invalid order`. It reads
  txids and userrefs as `order cancel` does, comma lists included, and takes a
  negative userref such as `-42`. A repeated id counts once, and fewer than 2 or
  more than 50 distinct ids, `--cl-ord-ids` included, is a `validation` error
  before anything is sent, as is an id that is neither a txid (`O…`) nor a
  userref. `ws batch-cancel` counts the same way. Give a negative userref its
  own argument (`-7 -42`): a comma list that starts with one reads as a flag.
- Live `futures batch-order` refuses a key it does not know, such as
  `reduce_only` for `reduceOnly`, instead of dropping it from the order.
- A futures order, edit or cancel that Kraken refuses exits 1 with an `api`
  error that names Kraken's status (for example `postWouldExecute`,
  `orderForEditNotFound`, `notFound`), instead of exit 0 with
  `"result": "success"`. Nothing was executed, so the error has no
  `verify_first`. A cancel of an order that already filled reports `filled` the
  same way.
- `futures batch-order` shows every row when a row has a status such as
  `notFound`, `orderForEditNotFound` or `wouldNotReducePosition`, instead of a
  `parse` error that hid the rows that executed.
- `futures edit-order` and `futures paper edit-order` without `--size`,
  `--price` or `--stop-price` are refused before anything runs: exit 2 with a
  usage error that asks for any one of them, or over MCP a refusal naming
  `size`, `price`, `stop_price`. Paper used to answer `order_edited`.
- `futures edit-order` on a stop, stop-limit or trailing stop shows the edited
  order instead of a `parse` error with `verify_first`. A refusal such as
  `cannotEditTriggerPriceOfTrailingStop` exits 1 with an `api` error naming the
  status.
- `futures open-orders` lists an open trailing stop, and `futures order-status`
  with two or more ids answers for all of them (each id is sent as its own
  `orderIds` value). Both failed before.
- `futures history-orders` and `futures history-triggers` read records with an
  empty value (`""`) or a trigger without trailing-stop options, instead of
  failing with a `parse` error from then on. An empty value stays `""` in the
  output.
- A spot write answered `EService:Deadline elapsed` carries
  `"verify_first": true`, over REST and over WS (`add_order`, `amend_order`,
  `batch_add`, `cancel_order`, `batch_cancel`, `cancel_all` and
  `cancel_all_orders_after`): Kraken may have placed it, so check its state
  before you send it again.
- A live workspace cancel that Kraken accepted is reported even when the ledger
  sync after it fails. The receipt then shows `"reconciled": false`.
- A live workspace cancel sends two `QueryOrders` and one `Balance` instead of
  three and two. A sync that does not complete is not retried in the same
  command: the next command folds it.
- `order cancel --cl-ord-id` records its `--reason` in the decision log once
  Kraken accepts the cancel, as a txid cancel does. It was dropped.
- `open-orders`, `closed-orders` and `query-orders` show an order placed with a
  relative price, such as a trailing stop at `+5%`, with the price as Kraken
  sends it (`"+5.0000%"`). Before, one such order made the whole list fail with
  a `parse` error. A signed `price2` is shown the same way instead of as an
  absolute price.
- A paper limit order that the market already crosses when you place it fills at
  once at the market-order price (the ask or bid, with any slippage) but never
  past its limit, as on Kraken, instead of at its own limit price. Its receipt
  keeps type `limit`, and the `paper buy`/`sell` JSON action is
  `limit_order_filled`. A resting limit that the market crosses later still
  fills at its limit.
- `explain pnl` labels such a fill `limit`, not `market`. Its spread and
  slippage figures do not change. Its journal `trade` line has a new
  `order_type` field; other fills' lines do not change. The spread and slippage
  explanations say "taker fill(s)" and "resting limit fill(s)" instead of
  "market fill(s)" and "limit fill(s)", in `explain pnl` and the lab scorecard.
- A paper `--validate` in a replay session prices off the tape. A market order
  validated there exits 0 instead of failing with no recorded mark, and a limit
  order is checked against the tape quote.
- A live or paper workspace refuses a relative price, which its ledger cannot
  cost. Before, `+10` passed a live workspace's funds check as 10.
- A live workspace refuses to sell what it does not hold, or to buy back with
  quote it does not hold. Before, a workspace holding no BTC could sell the
  account's BTC. What it holds is its ledger plus what its open orders have
  already filled, and each resting exit counts against it. An open order the
  venue did not answer counts all it could still bring in, but a market sell
  adds nothing until its fill is reconciled, so an outage can stop a
  BTC-denominated workspace from buying back. An over-allocated or unverified
  allocation never blocks the exit.
- `order cancel-all` on the whole account checks the Spot key before it asks for
  confirmation, like every other command that asks: with no key it fails with
  `auth` instead of asking, or of failing with `validation` when there is no
  terminal.
- `futures order buy`, `futures order sell` and `futures batch-order` check
  their arguments before the Futures key, like every other command: a bad
  `--price` or batch JSON with no key gets `validation` instead of `auth`.
- `futures cancel` and `futures paper cancel` with both `--order-id` and
  `--cli-ord-id` are a usage error (exit 2, a `validation` envelope with
  `-o json`) instead of exit 1, and an invalid-arguments refusal over MCP. The
  catalog's constraint reads "give exactly one".

### Futures paper

- An order's and a fill's `side` is `buy` or `sell`, as in spot paper and on the
  venue; a position stays `long` or `short`. The table column is `Side`.
- Refusals are reworded and no longer name CLI flags: an unknown order reads
  `order FP-00042 is not open`. `leverage must be between 1 and 200` and
  `fee rate must be between 0 and 1` replace messages that printed
  `Decimal::ONE`.
- A symbol must be a Kraken Futures wire symbol, `PF_`/`PI_` plus the contract
  (`PF_XBTUSD`), checked as kraken-api-sdk checks it. Lowercase input is still
  accepted and uppercased.
- A size, price, stop price or collateral above 1,000,000,000,000 is refused, as
  in spot paper, instead of overflowing.
- `batch-order` reads every row before it sends anything, and a refusal names
  the row (`Batch row 2: …`). It refuses a key it does not read, such as the
  live API's `reduceOnly` or `orderType`, an amount such as `"0_01"` (before,
  that filled 1), and an out-of-range leverage. A JSON number such as `0.000008`
  reads as written, and `"reduce_only": null` reads as false. A row the account
  refuses (margin, reduce-only) still fails alone, and its `error` no longer
  starts with `Validation error:`.
- A refusal for a missing price, stop price, trailing deviation or leverage
  names the flag to pass, as before. A missing leverage names both `--leverage`
  and `kraken futures paper set-leverage`.
- `positions` drops `maintenance_margin_fallback_used`, which was always false.
- When futures paper cannot fetch the ticker of a held or ordered symbol,
  `balance`, `status` and `positions` name it in `unpriced_symbols` and leave
  `last_reconciled_at` as it was. Before, nothing said it was unpriced and the
  account was stamped reconciled. An order fails only when its own symbol has no
  ticker. Each command fetches a ticker once instead of twice. An unpriced
  position is not charged funding until its ticker answers, and the `positions`
  table shows `—` for its Mark and Unrealized PnL.
- An IOC or FOK order typed in lowercase (`pf_xbtusd`) now walks the order book.
  Before, it saw an empty book and was cancelled.

- An IOC or FOK sell now fills against the order book. Kraken lists futures bids
  worst first, and the depth walk stopped at the first one, so every crossing
  sell found no depth. Books are now walked best price first.
- An IOC, FOK or post-only order whose ticker has no ask (buy) or bid (sell) is
  refused like a market order, instead of filling at 0 or being judged as
  crossing.
- A resting limit that becomes marketable is checked for margin when it fills,
  as stops already were. Its reserve was netted against a position that may have
  closed since; an unfunded fill is now cancelled into the history.
- A `batch-order` row whose IOC or FOK found no depth reports `success: false`
  with the reason. Before, it read as placed.
- An IOC or FOK never fills worse than its limit. The ticker and the order book
  are two fetches, and a fill the book allowed was priced at the ticker's touch.
- Orders, batch rows and `edit-order` check margin at the marks the account was
  just reconciled at, so the `available_margin` that `balance` shows is what the
  next order may use. Unrealized PnL used to count as zero. `edit-order` now
  reconciles first, like an order.
- A reduce-only stop, take-profit or limit fills what is left of a position
  closed in part since it was placed, instead of being cancelled. The history
  records the size it did not fill.
- A resting post-only order fills like a limit when the market reaches its
  price. Before, it was cancelled as if it took liquidity, so it never filled.
  Placement and an `edit-order` that changes its price hold it to one rule
  against a fresh quote: a post-only at or through the touch, or at or through
  the last trade (else the mark) it would fill against at once, is refused. An
  `edit-order` whose quote fails returns the feed's error, as an order does.
- Funding charges whole intervals and carries the rest of one to the next
  reconcile. Before, a reconcile 15 hours on charged one 8-hour interval and
  lost the other 7 hours.
- `reset --balance` works when the stored starting collateral is one this build
  refuses, such as one above 1,000,000,000,000 that 0.4 or 0.5 accepted.
- An order that adds to a position is margined at the position's leverage, which
  the merged position keeps: paper ignores the add-on's `--leverage`. Until it
  fills, a resting add-on holds margin at the lower of the two leverages, so it
  still fills if the position closes first. Before, a 50x add-on to a 2x long
  reserved a 50x margin and could leave the account over-margined.
- `edit-order` refuses to grow a reduce-only order past the position it reduces,
  as placement does. Shrinking one is always allowed.

### Trading pairs

- A base that ends in Z keeps it: paper buys of `XTZ/USD`, `CHZ/USD` and
  `REZ/USD` book XTZ, CHZ and REZ, not T, CH and RE. `--allow-pairs XTZ/USD`
  admits Tezos, not Threshold, and a live XTZ/USD market buy checks its funds at
  the Tezos price.
- Legacy codes read as modern ones: `ETH/XBT` and `XETHXXBT` trade as ETH/BTC,
  and `--currency XBT` holds BTC.
- A slashed pair splits at its slash, so `XRP/RLUSD` trades XRP for RLUSD
  instead of booking a made-up `XRPRL`.
- A replayed session fills a resting limit order spelled `XBTUSD` or `XXBTZUSD`
  at its pair's recorded mark. Before, it never filled.
- A pair with a second slash, such as `BTC//USD` or `ETH/USD/`, is refused as an
  unknown pair. Before, it was read as BTC/USD or ETH/USD.

### Tables

- `ticker` shows at most 50 pairs in table mode, on every `--watch` tick too,
  and its footer counts the rest. Before, `ticker --all` printed every pair and
  still said the rest were left out. JSON output still carries every pair.
- `export-status` lists each report in table mode, with its ID, report, format,
  status and creation time. Before, it printed "No results." even when reports
  existed.
- `positions --consolidation market` lists each consolidated position in table
  mode. Before, it printed "No results." even when positions were open.
- `paper buy` and `paper sell` print the same receipt as `order buy`, with
  `OrderSide` and `Type` rows; a market fill also shows its `Order ID`, and its
  `Trade ID` moves below `Price`.
- `order cancel` of a single order says `Order cancelled`, as in a paper
  workspace, instead of `Orders cancelled`. In a live workspace,
  `order cancel-all` says `All orders cancelled`, and with nothing open it leads
  with `Mode` and `Action` and shows `Cancelled 0` instead of a bare `Count`.
- `order cancel-all` with no workspace and `order cancel --cl-ord-id` print a
  receipt led by `Mode` and `Action` with a `Cancelled` count, instead of the
  raw `count` and `pending` fields.
- A paper trade reads its active session once, before it fills, so its quotes,
  decision log and receipt name the same session. A session that cannot be read
  fails the trade before the fill; a receipt no longer claims `session: none`
  for a session that changed during the trade.
- `futures positions` shows each position's unrealized P&L in table mode, in an
  `unrealizedPnl` column. Before, the table had a `fillTime` column that was
  always `-`, and no P&L. JSON output is unchanged.

### Secrets and private files

- A `kraken-shell` line with `--api-secret-file` or `--api-secret-stdin` gets a
  `validation` error. Before, it ran with the key of the shell session.
- A new account journal or JSONL log has mode 0600 (owner only). When kraken
  creates the config directory for a log or the instance ID, the directory has
  mode 0700. Existing files and directories keep their mode. To change them, run
  `chmod 600` on the journals and `chmod 700` on the config directory.
- `--help` no longer shows the value of `KRAKEN_OTP`.

### MCP

- A paper order that waits behind another call is refused, not sent as a real
  order, when the workspace turns live while it waits. Call it again to have it
  approved.
- `deposit addresses` (`--new` generates an address), `export-report` (it queues
  an export) and `auth set` (it replaces the stored key) are marked dangerous,
  46 commands in all. Over MCP, the first two now ask for approval.
- When the client cannot show an approval prompt, a refused dangerous call tells
  the model to show the user the exact call and send `acknowledged` only after
  they approve it. The server instructions and the `acknowledged` description
  say the same.
- Tool annotations match the gate: a tool that writes only local or paper state,
  such as a paper order inside a paper workspace or `kraken_session_note`, is no
  longer read as destructive. `kraken_workspace_create` now sets the hint
  instead of leaving it to the client's default.

### CLI

- `kraken -o json` with no command prints a `validation` envelope and exits 2,
  so an `-o json` run always prints JSON. `kraken` alone still prints the help.
- A usage error with `-o json` bundled after other short flags, such as
  `-vo json`, `-vojson` or `-vo=json`, prints the `validation` envelope instead
  of plain text. An `-o` taken as another option's value, as in
  `--price -o json`, no longer selects JSON: the plain-text usage error names
  `json` as an unexpected argument. An `-o json` after `--` no longer selects
  JSON either.
- A bad value for a `ws add-order` enum flag, such as `--side` or `--stp-type`,
  lists the accepted values, and `--help` lists them too. The `--time-in-force`
  help now includes `fok`. Values stay case-insensitive:
  `kraken fees --side BUY` still works.
- `plugin init` writes "A kraken-cli indicator extension" in the scaffold's
  `SKILL.md`, not "A indicator extension".
- After the first successful `kraken playground` or `kraken explain pnl` that a
  person runs at a terminal, `kraken` prints one line on stderr with a link to
  the GitHub repository, and never again. It never prints with `-o json`, in CI,
  under `kraken-mcp`, or when an agent identifies itself.

### Recording

- Live spot WS streams decode Kraken's `status` updates, which arrive about
  every 10 s without `connection_id`. `ws` prints each one, not only the first.
  `ws`, `record`, `session start` and `playground` no longer warn about them.
  `explain pnl` checks the missed resting fills of a session recorded on the
  live feed with this release. It still refuses a session recorded before.
- `record` prints a `backends_left_behind` line on stderr when an append skips a
  backend the tape already holds, such as `--to jsonl` on a tape also recorded
  to DuckDB, which would otherwise stop at its last window without a word.

### Agent guidance

- The fee skills read the account's live rates with `kraken fees` and state no
  Kraken rate; the paper skills call the maker and taker rates paper defaults.
  DCA buys include the fee in their size, so each buy is slightly smaller. The
  skills no longer use the deprecated futures fee-schedule commands.
- After `"verify_first": true`, a bonded Earn deallocation counts as done once a
  new `unbonding` or `exit_queue` entry appears.
- The `network` and `websocket` error guidance and the error-recovery and TWAP
  skills share one spot lookup before resending an order: `open-orders` and
  `closed-orders` by `--cl-ord-id`. An order sent without one is not resent; a
  human checks the account.
- The error-recovery skill looks up what each write meant to change before a
  retry: a cancel's order status, an amend's fields, an Earn move's allocation,
  a futures write's open orders or positions, and a withdrawal's or transfer's
  status and ledgers, not only a placement.

### Telemetry

- Every API request now names the command that sent it, its product, and whether
  it acts on the real account or a paper one, in `X-Kraken-Command`,
  `X-Kraken-Product` and `X-Kraken-Mode`. A signed request is always `live`.
  `X-Kraken-Invocation-Id` is shared by every request of one command run, so a
  run counts once however many requests it sends. `X-Kraken-Front-End` says
  whether `kraken`, `kraken-shell` or `kraken-mcp` ran it, and under
  `kraken-mcp`, `X-Kraken-Mcp-Client` carries the name the MCP client gave
  itself. No header carries a command's arguments. Opt out with
  `--no-attribution` or `KRAKEN_NO_ATTRIBUTION=1`.

### Security

- Dependency updates fix RUSTSEC-2026-0649 and RUSTSEC-2026-0650 (serde_json
  1.0.157). The second let a crafted JSON document overflow the stack while it
  was parsed, for example as the arguments of a `kraken-mcp` tool call.

## [0.5.1] - 2026-10-29

Patch release: documentation. Commands, flags and output are unchanged.

- The README walks from install to sign-in to a first real order: market data,
  paper practice, `kraken auth login`, an account check, a `--validate` preview,
  then the order. It shows how to size a market buy in quote currency with
  `--oflags viqc`, and how to confirm the fill with `query-orders`.
- A section for agents trading real money: validate first, confirm with the
  human, use a fresh `--cl-ord-id`, and look a write up before sending it again
  after a `network` error. The `network` entry in `agents/error-catalog.json`
  names the lookup for each kind of write, Earn moves included, and the Earn
  skill records the allocation before each move so that a timed-out call can be
  checked.
- Market counts in the README and agent docs match the live listings: 170+
  xStocks, 12 forex pairs, and 200+ perpetuals with up to 100x on BTC, ETH and
  SOL. `PF_SPXUSD` is the SPX6900 token, not the S&P 500 index.
- The README, `CONTEXT.md` and the MCP skill show the Codex (TOML) and VS Code
  (`servers` key) MCP configs, and no longer list ChatGPT among the clients that
  start a local server.
- The MCP docs and the setup skills warn that the `feedback` tool can upload a
  local file it names, with no approval step. Drop `feedback` from `-s` for an
  agent that reads untrusted input.
- Smaller corrections across the auth, MCP and streaming docs, such as
  `auth reset` deleting every stored key and `record` capturing market-data
  channels only.

## [0.5.0] - 2026-10-27

Sign in from the browser, run the MCP server and the REPL as their own binaries,
take a paper strategy live, and package a finished session as a recipe. The
catalog lists 188 commands in 15 groups; `kraken-mcp` serves 152 of them as MCP
tools. The project is still alpha: test with paper trading first.

### Upgrading from 0.4.1

These changes need action from scripts, agents or MCP clients.

- **The MCP server and the REPL are separate binaries.** Use `kraken-mcp`
  instead of `kraken mcp` and `kraken-shell` instead of `kraken shell`. Run the
  installer again before you update an agent plugin: the plugins now start
  `kraken-mcp`. In a client config, `-s` and `--allow-dangerous` work as before;
  pass API keys as `KRAKEN_API_KEY` and `KRAKEN_API_SECRET` in the client's
  environment. After a source install, run
  `cargo uninstall kraken-mcp kraken-shell` before installing `kraken-cli`.
- **REST output carries the fields the CLI models.** Fields Kraken adds are no
  longer passed through. `query-orders` returns the same order shape as
  `open-orders`, `query-trades` the same fill shape as `trades-history`, and
  `auth test` reports `balances` like `balance`. JSON objects keep the server's
  order instead of sorting keys.
- **MCP tool calls.** A dangerous call goes to the operator through MCP
  elicitation; `acknowledged: true` applies only to clients that cannot show
  one. Results larger than 256 KiB are refused with the arguments that narrow
  them, results over 16 KiB come back as `structuredContent` only, and a result
  that is not a JSON object arrives as `{"result": ...}`.
- **Catalog schema 2.0.0.** `parameters` became `input_schema` (JSON Schema),
  `auth_required` became `credentials`, `global_flags` is gone, and positional
  arguments moved from `command` to `usage`. New fields: `effect`, `reach`,
  `tool`, `why` and `constraints`.
- **`kraken record` writes JSONL by default.** It wrote DuckDB before. Pass
  `--to duckdb` (or `--to duckdb,jsonl`) to keep appending to a 0.4.x DuckDB
  tape. Release binaries read and write DuckDB; a source build needs
  `--features record-duckdb` to do either.
- **Futures paper accounts.** Open orders saved by 0.4.1 use the old type
  spelling and are not migrated: delete `<config-dir>/paper/futures_state.json`
  and run `kraken futures paper init`.
- **The Claude Code plugin no longer asks for an API key.** Its tools need none,
  and it no longer passes a key saved under 0.4.x to `kraken-mcp`; `kraken-mcp`
  still reads the active key stored by `kraken auth set` or `kraken auth login`.
- **`kraken feedback` keeps no local copy.** Its output no longer has `id` and
  `path`; you can delete `<config-dir>/feedback.duckdb`.

### New commands

| Command                                 | What it does                                                      |
| --------------------------------------- | ----------------------------------------------------------------- |
| `kraken auth login`                     | Sign in in the browser; saves a restricted, expiring Spot API key |
| `kraken auth switch api-key\|sign-in`   | Choose which stored key signs requests                            |
| `kraken recipe create\|list\|show\|run` | Package a stopped paper session and run it again                  |
| `kraken plugin init\|list`              | Scaffold a dependency-free extension over the CLI's JSON output   |
| `kraken lab curve`                      | The full marked equity series behind `lab score`                  |
| `kraken-mcp`, `kraken-shell`            | The MCP server and the REPL, installed next to `kraken`           |

`auth login` needs a terminal, so a script or an agent cannot create a key. The
key has no withdrawal rights and expires after 90 days unless `--valid-for` says
less; `--read-only` creates a key that cannot trade, and `--no-browser` only
prints the sign-in URL. `auth reset` deletes the local copy only: delete the key
in the Kraken UI to revoke it at once. An older release ignores the sign-in key
and can drop it from `config.toml`, so delete it in the Kraken UI before you
downgrade.

### Changed commands

- `workspace create --mode live` and `workspace promote` now work. A live
  workspace is a budget-fenced allocation of the real account: creation checks
  the allocation against the real balance, orders print a live banner on stderr,
  and venue fills are reconciled by transaction ID.
- `ticker --all` returns every tradable pair, `ticker --watch <SECONDS>` streams
  snapshots as NDJSON, and one call can mix asset classes.
- Orders are checked before they reach Kraken: a Spot `*-limit` order needs
  `price2`, a futures order takes only the prices its type uses, and sizes and
  prices must be decimals.
- `auth show` (alias `auth status`) names the key in use and says when a flag or
  an environment variable overrides it.
- `kraken setup` without a terminal fails with a `validation` error that names
  `KRAKEN_API_KEY` and `KRAKEN_API_SECRET`. `setup` and `auth set` refuse an API
  secret that is not valid base64.
- `session show` includes the strategy label and parameters. Streams print a
  `reconnected` event on stdout after a reconnect.
- With `-o json`, commands that write their own output no longer print a
  trailing `{}`.

### Fixed

- A timed-out order, cancel, withdrawal or transfer is never sent again. When it
  may have executed (a timeout, a broken connection, a 5xx, or an accepted reply
  that does not decode), the error envelope carries `"verify_first": true`,
  whatever its category: check open orders or history before retrying.
  ([#51](https://github.com/krakenfx/kraken-cli/pull/51), thanks @SashaMIT)
- MCP tools whose result is a JSON array, such as `kraken_deposit_status`, work
  in strict clients. ([#52](https://github.com/krakenfx/kraken-cli/issues/52))
- Futures paper: editing a trailing stop's `--stop-price` moves its trigger,
  `orders` and `order-status` show stop price and trigger signal, and stop,
  take-profit and trailing-stop orders net their margin against an opposite
  position. ([#54](https://github.com/krakenfx/kraken-cli/pull/54),
  [#55](https://github.com/krakenfx/kraken-cli/pull/55),
  [#56](https://github.com/krakenfx/kraken-cli/pull/56), thanks @theghostmac)
- Private futures requests with query parameters are signed correctly, the
  futures history commands reach the history API, and a trailing stop sends its
  deviation unit in the documented spelling.
- `order cancel-batch` and `export-delete` send the request shape the API takes.
- Futures paper computes money in `Decimal`; its state file still stores JSON
  numbers, as 0.4.1 did.
- History responses (`ledgers`, `trades-history`, `closed-orders` and the
  others) keep the server's newest-first order.
- Replay sessions are refused on the real account and on live workspaces.
- README badges link to the release, the license and the install section.
  ([#50](https://github.com/krakenfx/kraken-cli/pull/50), thanks @sashaphmn)

### Security

- Dependency updates fix RUSTSEC-2026-0258 (h2 0.4.16), RUSTSEC-2026-0285,
  -0346, -0348 and -0349 (rustls 0.23.46), RUSTSEC-2026-0382 (rustls-webpki
  0.103.16), RUSTSEC-2026-0381 and -0383 (webpki-roots and webpki-root-certs
  1.0.10), RUSTSEC-2026-0367, -0368 and -0369 (zip 9.0.5), RUSTSEC-2026-0385
  (ctutils 0.4.6) and RUSTSEC-2026-0386 (tokio 1.53.3), and replace the yanked
  chacha20 0.10.1 and clipboard-win 5.4.1.
- Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## [0.4.1] - 2026-08-07

Patch release: financial detail in the MCP audit stream.

The per-invocation audit records the MCP server writes to stderr now identify
the financial context of every call. `tool_call` and `tool_result` lines carry
the trading mode — paper or live, re-resolved on every call so a mid-session
workspace promotion is visible — and `tool_call` lines add the values of
allowlisted financial arguments (amounts, assets, pairs, prices). Values outside
the allowlist, such as credentials and free-form text, never reach the log.

## [0.4.0] - 2026-07-27

Version 0.4.0 adds a repeatable research loop around the trading CLI. Users can
isolate a paper account, record a market window, preserve decisions, replay the
same observations, and grade the result against criteria fixed in advance.

The release exposes 173 request/response commands in 14 groups and ships 59
agent skills. Streaming and recording remain CLI-only. The project is still
alpha software: test with paper trading and use least-privilege credentials.

### Research workflow

**Workspaces** are durable account scopes. Creation also funds the paper
account, eliminating half-created states. Each workspace records its capital,
currency, fees, slippage, and optional pair restrictions. Resets open a new
journal epoch without deleting history. Reports separate session activity,
manual trades, resets, reconciliation drift, and current equity.

The familiar spot order verbs route to simulated execution inside a paper
workspace and retain live behavior outside one. Named live workspaces are
blocked until credentials can be scoped safely.

**Sessions** are recorded windows over a workspace journal. They preserve
opening and closing valuation, market data, provenance, fills, and decision
notes. A separate typed state cell lets an agent resume without mixing its
cursor into the evidence. Sessions distinguish recording, stopped, aborted, and
damaged states; repeated stops return the existing result.

**Tapes** store WebSocket data in DuckDB, JSONL, or both. They carry symbols,
channels, time bounds, integrity counters, and completion state. SIGINT and
SIGTERM finalize every backend. Concurrent writers are refused, readers can
coexist with a writer, and finalized tapes can be appended or replayed.
Incomplete captures cannot masquerade as replayable evidence.

`--monitor` adds JSONL diagnostics on stderr for latency, throughput, gaps,
staleness, heartbeats, reconnects, dropped events, and parse failures. Stdout
remains reserved for command data.

**Lab experiments** seal a hypothesis, thresholds, and optional live/replay plan
before results exist. The lab verifies the seal, identifies the next run, checks
tape hashes, scores stopped sessions, and compares every planned result.
Failures remain visible rather than disappearing from a comparison.

Scoring covers return, drawdown, fees and execution friction, turnover, hit
rate, profit factor, trade counts, and slippage sensitivity. `explain pnl`
reconciles the stop total across price movement, fees, spread, slippage,
residual differences, missed-fill counterfactuals, and recorded decisions.

### Automation contracts

The public catalog describes parameters, allowed values, authentication,
examples, and safety annotations for all request/response commands. MCP exposes
those commands through the same parser and dispatcher as the CLI. Unknown MCP
arguments now fail with the accepted names instead of being dropped.

JSON-formatted parser failures use the stable error envelope. Rate-limit errors
include retry guidance, a retryable flag, and the relevant Kraken documentation
URL. Workspace, session, tape, experiment, and P&L request/response operations
are available through MCP; long-running streams are not.

Financial values in workspace and session contracts use exact decimal strings.
Pair restrictions are enforced before price lookup or journal mutation. Damaged
manifests, journals, tapes, and seals fail closed. Destructive resets require
confirmation, and futures-paper mutations are refused inside a workspace because
that simulator still has one global account.

Release archives are built with cargo-dist for Apple Silicon and Intel macOS
plus ARM64 and x86-64 Linux. Archives include SHA-256 checksums, provenance
attestations, and Minisign signatures.

### Changes requiring migration

- `paper init`, `paper reset`, `paper status`, and `paper balance` remain as
  compatibility aliases, but lifecycle responses now use the workspace contract.
  Amounts are decimal strings.
- `paper reset` can change capital, currency, fee, and slippage for the new
  epoch. Unattended resets require the global `--yes` flag.
- Recording vocabulary now uses **tape**. `record --dataset` remains a CLI
  alias, but output and stored metadata use `tape`.
- MCP tool `kraken_dataset_list` is replaced by `kraken_tape_list`; its replay
  reference field is `tape`, not `dataset`.
- Playground lifecycle commands moved to `session start`, `stop`, `list`,
  `show`, and `note`. Bare `kraken playground` remains the guided demo.
- `--session` and session references now accept `latest`, `s<N>`, or a unique
  label. Reusable recordings use `tape:<NAME>`; session recordings use
  `session:s<N>`.
- MCP argument names follow the CLI. Existing aliases still work, but unknown
  names are rejected.

### Upgrade from 0.3.2

1. Re-list MCP tools and refresh cached schemas.
2. Replace `kraken_dataset_list` with `kraken_tape_list`.
3. Read paper lifecycle responses as workspace contracts with decimal strings.
4. Add `--yes` to unattended resets.
5. Select paper accounts with `--workspace <NAME>` or `KRAKEN_WORKSPACE=<NAME>`.
   Empty, omitted, and `default` select the flat real-account layout.
6. Replace playground lifecycle calls with session commands.
7. Update recording references to `tape:<NAME>` or `session:s<N>`.

### Release facts

- Version: 0.4.0
- Minimum Rust version: 1.97
- Catalog: 173 request/response commands in 14 groups
- Skills: 59
- Previous release: 0.3.2

## [0.3.2] - 2026-04-20

Version 0.3.2 is the previous public release.

[Unreleased]: https://github.com/krakenfx/kraken-cli/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/krakenfx/kraken-cli/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/krakenfx/kraken-cli/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/krakenfx/kraken-cli/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/krakenfx/kraken-cli/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/krakenfx/kraken-cli/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/krakenfx/kraken-cli/releases/tag/v0.3.2
