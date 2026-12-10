# Workspaces, sessions, and research

Beyond single orders, the CLI runs a research loop on paper:

1. A **workspace** gives a strategy its own capital and ledger.
2. A **session** records an evaluation window.
3. A **tape** preserves replayable market data.
4. A **lab experiment** seals the hypothesis and pass criteria before the first
   run.

```bash
# Create a paper workspace with its own $10,000.
kraken workspace create momentum --capital 10000 --mode paper --fee-rate "$PAPER_FEE_RATE" -o json && {
  export KRAKEN_WORKSPACE=momentum

  # Record in one terminal.
  kraken session start --symbols BTC/USD --channels ticker,trade \
    --label baseline --to jsonl -o json
}
```

After the session starts, trade in another terminal and preserve the rationale.

```bash
export KRAKEN_WORKSPACE=momentum
kraken paper buy BTC/USD 0.01 -o json
kraken session note --kind buy --symbol BTC/USD \
  --reason "breakout held above the prior high" -o json
kraken session stop -o json

# Review the closed window.
kraken session show --session baseline -o json
kraken explain pnl --session baseline -o json
kraken workspace report momentum -o json
```

For repeatable experiments, freeze the plan before the first session. A replay
leg names a finalized tape: `replay:session:s1` is the baseline session above,
the first one in this workspace (`kraken session list` shows each ordinal).

```bash
kraken lab new breakout-v1 \
  --hypothesis "a confirmed breakout produces positive net return" \
  --min-return-pct 0 --max-drawdown-pct 2 --min-fills 1 \
  --session live:5m --session replay:session:s1 -o json

kraken lab next breakout-v1 -o json
kraken lab compare breakout-v1 -o json
```

`--session live:5m` plans a 5-minute session on live prices inside the paper
workspace; it places no real orders. When you are done, run
`unset KRAKEN_WORKSPACE` so later commands reach your real account again.

The command tables below cover each surface, except `kraken record` and
`kraken tape list`, which are in the [command reference](commands.md).
Machine-readable contracts live in
[agents/tool-catalog.json](../agents/tool-catalog.json).

## Strategy workspaces

A workspace is an allocation with a ledger. You give it capital, it records
everything that happens to that capital, and it reports P&L against it.

There are three scopes, and one command vocabulary across all of them:

| Scope          | Capital is                       | Fills come from               | `kraken order buy`        |
| -------------- | -------------------------------- | ----------------------------- | ------------------------- |
| No workspace   | your whole account               | the venue                     | real order, whole account |
| `--mode paper` | simulated, minted                | the simulator, at live prices | simulated                 |
| `--mode live`  | **a slice of your real account** | the venue, reconciled by txid | **real order**            |

Because the middle and bottom rows share a vocabulary, moving a strategy from
paper to live teaches you nothing new. You test with `order buy`, `open-orders`,
`balance`, `workspace status`, `trades-history`, and `workspace report`, and
after promotion you keep using exactly those. The verbs stay the same, and there
is no separate live command set. Inside any workspace, `order buy` and `sell`
take only `--type`, `--price`, `--validate` and `--reason`; `--cl-ord-id`,
`--oflags` and the other advanced flags work only with no workspace selected.

Because the commands are identical, the _output_ is what has to tell you where
you are. Order and status tables lead with a `Mode` row, order and trade lists
put `[PAPER]` or `[LIVE]` in their first column header, and the JSON carries a
`mode` field. A paper balance table carries no marker. The live warning is a
`kraken::real_money` log event on stderr, in the configured log format (JSON by
default), and `RUST_LOG` cannot silence it. When a URL override points the
account at a host that is not one of Kraken's API hosts, the warning names that
host in `custom_host` and reads
`live: this goes to the account at <host> (custom endpoint; may be real money)`:
a proxy there may still reach the real account. The same `order buy`, in the two
modes:

![Paper workspace and live workspace receipts from the same kraken order buy command](../assets/paper-vs-live.png)

<details>
<summary>The same two receipts as text</summary>

```text
$ kraken order buy BTC/USD 0.01 --type limit --price 30000     # paper workspace
┌───────────┬───────────────────────────┐
│ Mode      ┆ [PAPER] Simulated Trading │   ← simulated, no money moved
│ Session   ┆ none                      │   ← the recording session, if any
│ Workspace ┆ sandbox                   │
│ Action    ┆ Limit buy order placed    │
│ Order ID  ┆ PAPER-00003               │   ← a minted id
│ …         ┆ …                         │
└───────────┴───────────────────────────┘

$ kraken order buy BTC/USD 0.01 --type limit --price 30000 --log-format compact
… WARN kraken::real_money: live: this goes to the real Kraken account. workspace 'prod' is an allocation ledger over that account, not a separate balance workspace=prod
┌─────────────┬──────────────────────────────────────────────┐
│ Mode        ┆ [LIVE] Real Money                            │   ← a REAL order at Kraken
│ Workspace   ┆ prod                                         │
│ Scope       ┆ REAL orders — allocation of the real account │
│ Action      ┆ Limit buy order placed                       │
│ Order ID    ┆ OQABCD-1EFGH-2IJKLM                          │   ← a venue txid
│ …           ┆ …                                            │
│ Backing     ┆ backed                                       │   ← what backs it
│ Account     ┆ 5000 USD                                     │
│ Unallocated ┆ 4000 USD                                     │
│ Spendable   ┆ 700 USD                                      │
└─────────────┴──────────────────────────────────────────────┘
```

</details>

Both modes print the same core rows, with the same names and in the same order
(`Mode`, `Action`, `Order ID`, `Pair`, `OrderSide`, `Type`, `Volume`, `Price`),
so a script or an agent reads one format. A paper receipt adds `Session` and
`Workspace` right after `Mode`. A live receipt adds `Workspace` and `Scope`
there and ends with the backing rows (`Backing`, `Account`, `Unallocated`,
`Spendable`). `Mode` answers "is this real money?" and `Scope` answers "whose
money?", including with no workspace at all:

| Where you are  | `Mode`                      | `Scope`                                        |
| -------------- | --------------------------- | ---------------------------------------------- |
| No workspace   | `[LIVE] Real Money`         | `the WHOLE real account, no workspace limit`   |
| `--mode paper` | `[PAPER] Simulated Trading` | no row (a `Workspace` row names it)            |
| `--mode live`  | `[LIVE] Real Money`         | `REAL orders — allocation of the real account` |

Three further signals mark a live workspace's output:

1. stderr carries the `kraken::real_money` warning on every order, cancel, and
   read of the live workspace's ledger (`--validate` dry runs excepted). A paper
   order placed while no session is recording logs a different warning there
   (`no active session`), which does not mean real money.
2. Closing rows (`Backing`, `Account`, `Unallocated`, `Spendable`) set the
   allocation against your real balance. Wide tables such as `open-orders` print
   the same facts as labeled footer lines.
3. Order IDs are the venue's own transaction IDs, never `PAPER-…`.

In `-o json` the same facts are `"mode": "live"`, `"scope": "allocation"`,
`"reconciled"`, and the `backing` object.

`workspace create --mode live` and `workspace promote` explain the allocation
once, at the moment you opt in: in full when they prompt you or with `-o table`,
otherwise as one `kraken::real_money` warning.

The fee and slippage rates describe the simulator's fill model and therefore
apply to paper only: `--maker-fee-rate`, `--taker-fee-rate` (or `--fee-rate` for
both) and `--slippage-rate`. A live workspace's fills carry Kraken's own fee, so
its tables print `Fees: Kraken's own, charged per fill` instead of the rates,
and its capital row is labelled `Allocation` rather than `Capital`, because it
is a claim on money you already have, not capital the CLI minted.

### What a live allocation is, and is not

Say your account holds 1 BTC and you allocate 0.1 BTC to a workspace.

It is a real carve-out for accounting. Orders are real, fills are the venue's
own (reconciled by transaction ID, so the P&L is real and not notional), and
this CLI checks the allocation before every order. A spend the workspace's own
ledger cannot fund is refused before the venue sees it, the same way a paper
workspace refuses an order its capital cannot fund. The live check skips the
simulator's fee padding, so its numbers always match `workspace balance` rather
than paper's fee-padded refusals. Creating the workspace verifies your account
actually holds the allocation, net of what other live workspaces already claim,
and refuses if it does not.

It is not a subaccount, and Kraken enforces none of it. Funds, permissions and
positions stay shared with the whole account, so anything else using the same
API key (another workspace, another tool, the web UI) can spend allocated money.
That residual is reported rather than hidden: every live command carries a
`backing` object setting the allocation against your real balance. Nor is it a
security boundary: the workspace is plain local state (a manifest and a journal
on disk, not tamper-evident), so use it to scope and attribute an agent's
trading, never to contain an agent you do not trust.

```bash
kraken workspace balance -o json | jq '.backing'
# { "status": "backed", "asset": "BTC", "allocation": "0.1",
#   "account": "1", "allocated_elsewhere": "0.15",
#   "unallocated": "0.75", "spendable": "0.0975" }
```

`spendable` is the ledger's own figure: the allocation-asset balance free of
resting orders. An agent can size an order with it without a refusal round-trip.
For orders that spend the allocation asset it is exactly what the pre-order
check compares a spend against; an order on a pair carrying the allocation on
neither leg is gated in its own funding leg instead. A refusal itself is
structured the same way in both output modes: the JSON envelope carries
`refusal` (`allocation_budget`, `over_allocated`, or `unverified`) with
`available`/`required`/`backing` as typed fields, and the table render prints
the same facts as rows.

`status` is `backed`, `over_allocated`, or `unverified`. An over-allocated
workspace stops spending the allocated asset until you move funds back into the
account, and an unverified one (the real balance could not be read) stops
spending until it can be checked again, exactly as `workspace create` refuses an
allocation it cannot verify. Neither status blocks the order that pays that
asset back in by closing a position the workspace holds. That exit must fit what
the workspace ledger holds plus what its open orders have already filled. An
open order the venue did not answer counts all it could still bring in, but a
market sell adds nothing until its fill is reconciled. During an outage, a
BTC-denominated workspace may therefore be unable to buy back what it sold at
market.

### What carries over, and what cannot

Everything you use to run and review a strategy carries over. Recorded sessions
work in a live workspace: `session start` opens a window at your real equity,
records market data alongside your decisions, and `session stop` reconciles the
window by transaction ID. `explain pnl` decomposes it into price movement, fees
and spread exactly as it does on paper, and `workspace report`, `open-orders`,
`balance` and `trades-history` all read the same ledger.

Four things are refused in a live workspace, and each says so when you hit it:

| Refused                                                     | Why                                       | Instead                           |
| ----------------------------------------------------------- | ----------------------------------------- | --------------------------------- |
| `paper buy`/`sell`/`orders`/`cancel`/`cancel-all`/`history` | simulates fills                           | `order buy`, or a paper workspace |
| `session start --from tape:…`                               | replay settles fills from recorded prices | record live (omit `--from`)       |
| `lab new --session replay:…`                                | sealing a leg this scope cannot run       | seal replay plans on paper        |
| `workspace reset`                                           | the journal holds real venue fills        | reset a paper workspace           |

Some verbs have no paper equivalent, so they are refused inside any paper or
live workspace: `order amend`, `edit`, `batch`, `cancel-batch` and
`cancel-after`; `withdraw`, `withdrawal cancel` and `wallet-transfer`;
`earn allocate` and `deallocate`; `subaccount create` and `transfer`;
`export-delete` and `export-retrieve`; `futures order`, `edit-order`, `cancel`,
`cancel-all`, `cancel-after`, `batch-order`, `transfer`, `wallet-transfer`,
`set-leverage`, `set-pnl-preference` and `set-subaccount-status`; and the `ws`
order methods. Run them with no workspace selected. Futures paper is refused
too, apart from eight reads, because its state is global (see
[Futures Paper Trading](paper-trading.md#futures-paper-trading)).

Scoring is not refused. `lab show`, `lab score`, `lab compare` and `lab next`
keep reading the experiment that justified the promotion. A scorecard folds the
session's own journal window and marks it against the tape recorded beside it,
so a paper-era session re-scores to the same numbers after the switch. That
matters because `workspace promote` grades its own checklist through the same
read. The scorecard is stamped with the scope it came from, so a live
workspace's sessions can never be mistaken for paper evidence.

The paper workspace is still worth keeping after promotion: it stays the place
you seal and run new hypotheses, replay legs included, while the live workspace
runs the one that already passed.

| Command                                                                                                                                                                                               | Description                                                                                                                                                                                                                                                        |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `kraken workspace create <NAME> --capital <AMOUNT> --mode paper\|live [--currency USD] [--fee-rates-from PAIR] [--maker-fee-rate R] [--taker-fee-rate R] [--slippage-rate R] [--allow-pairs PAIR...]` | Create a paper ledger, or allocate part of the real account to a live one. The fee and slippage rates configure the simulator and apply to `--mode paper` only; `--mode live` needs working credentials so the allocation can be checked against your real balance |
| `kraken workspace list`                                                                                                                                                                               | List named workspaces plus the real-account `default` workspace                                                                                                                                                                                                    |
| `kraken workspace show [NAME]`                                                                                                                                                                        | Show the durable workspace contract                                                                                                                                                                                                                                |
| `kraken workspace status [NAME]`                                                                                                                                                                      | Mark account equity and P&L                                                                                                                                                                                                                                        |
| `kraken workspace balance [NAME] [--hide-zero]`                                                                                                                                                       | Fold balances from the local journal; `default` delegates to Kraken                                                                                                                                                                                                |
| `kraken workspace reset [NAME] [--capital N] [--currency C] [--fee-rates-from PAIR] [--maker-fee-rate R] [--taker-fee-rate R] [--slippage-rate S] [--yes]`                                            | Start a new capital epoch on a paper workspace while retaining history; the options re-parameterize it (live workspaces refuse)                                                                                                                                    |
| `kraken workspace report [NAME]`                                                                                                                                                                      | Report session, manual-trade, reset, drift, and total account results                                                                                                                                                                                              |
| `kraken workspace promote [NAME]`                                                                                                                                                                     | Promote qualified paper evidence to live execution                                                                                                                                                                                                                 |

Select a workspace with `--workspace <NAME>` on one command, or with
`export KRAKEN_WORKSPACE=<NAME>` for every later command in the same shell.

Both modes keep the same event-sourced journal, so `workspace status`,
`balance`, `report`, and `explain pnl` read identically; only the source of
fills differs.

Without a workspace, order verbs address the whole account exactly as before.

## Recorded sessions

| Command                                                                                                     | Description                                                              |
| ----------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| `kraken session start --symbols <PAIR...> [--label LABEL] [--experiment NAME]`                              | Start a live recorded evaluation window                                  |
| `kraken session start --from tape:<NAME> [--speed N] [--label LABEL] [--experiment NAME]`                   | Start a replay-backed paper session                                      |
| `kraken session stop`                                                                                       | Finalize the active session and its account window                       |
| `kraken session list`                                                                                       | List sessions and their derived state                                    |
| `kraken session show [--session latest\|s<N>\|LABEL]`                                                       | Inspect the window, provenance, and valuation                            |
| `kraken session note --kind buy\|sell\|cancel\|skip\|alert --reason <TEXT> [--symbol PAIR] [--order-id ID]` | Append the reasoning behind a decision                                   |
| `kraken session decisions [--session REF]`                                                                  | Read the stable decision-log contract                                    |
| `kraken session state get [--session REF]`                                                                  | Read an agent's typed resumption cursor                                  |
| `kraken session state set [FIELDS...]`                                                                      | Replace the active session's resumption cursor                           |
| `kraken replay [--session REF] [--speed N]`                                                                 | Play a recorded session's timeline back to stdout                        |
| `kraken playground [--symbols PAIR...] [--template SKILL] [--for 1h]`                                       | Start a recorded session in the initialized `playground` paper workspace |

`session start`, `record`, `replay`, `playground`, `recipe run`, and `streamd`
are CLI-only streams. Request/response operations around them remain available
through MCP.

## Recipes

| Command                                                                                                | Description                                                                                              |
| ------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------- |
| `kraken recipe create <NAME> [--from-session REF] [--driver SKILL] [--description TEXT] [--overwrite]` | Derive a reusable recipe from a stopped paper session: an editable `recipe.json` plus a draft `SKILL.md` |
| `kraken recipe list`                                                                                   | List the local recipe library                                                                            |
| `kraken recipe show <NAME>`                                                                            | Show a recipe's contract and where its artifacts live                                                    |
| `kraken recipe run <NAME> [--for 15m] [--from REF] [--speed N] [--experiment NAME] [--real-account]`   | Use its initialized paper workspace and start the session it records; `--real-account` asks first        |

A recipe records what to run again (driver skill, frozen strategy params, market
feeds, and provenance) as one portable directory under the global config dir. It
is an editable input, not sealed evidence; the lab's experiments keep the
sealing role.

## Extensions

| Command                                                                                                  | Description                                                                              |
| -------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `kraken plugin init <NAME> --lang python\|bash [--kind indicator\|alert\|exporter\|driver] [--path DIR]` | Scaffold a runnable extension: entrypoint, `extension.json`, loadable `SKILL.md`, README |
| `kraken plugin list`                                                                                     | List scaffolded extensions: name, kind, language, entrypoint                             |

There is no plugin ABI: the CLI's versioned JSON output is the extension API.
The scaffolded entrypoint shells out to `kraken ... -o json` and prints;
kraken-cli never executes extension code.

## Autoresearch Lab and P&L

| Command                                                | Description                                               |
| ------------------------------------------------------ | --------------------------------------------------------- |
| `kraken explain pnl [--session REF]`                   | Decompose a stopped session's P&L and attribute decisions |
| `kraken lab new <NAME> [EXPERIMENT OPTIONS...]`        | Freeze a hypothesis, criteria, and session plan           |
| `kraken lab show <NAME>`                               | Verify and show a sealed experiment                       |
| `kraken lab next <NAME>`                               | Return the next planned session command                   |
| `kraken lab score [--session REF] [--experiment NAME]` | Score a stopped session mechanically                      |
| `kraken lab curve [--session REF]`                     | Emit the marked equity curve point by point               |
| `kraken lab compare <NAME>`                            | Compare every planned session, including named failures   |

`session state` is operational; decisions, fills, marks, and sealed criteria
remain the evidence used for replay and scoring.
