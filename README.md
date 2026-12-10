<!-- markdownlint-disable MD033 MD013 MD041 -->
<p align="center">
  <img src="assets/logo.png" alt="Kraken logo" width="110" />
</p>
<!-- markdownlint-enable MD033 MD013 MD041 -->

# Kraken CLI

[![GitHub stars](https://img.shields.io/github/stars/krakenfx/kraken-cli?style=social)](https://github.com/krakenfx/kraken-cli)
[![version](https://img.shields.io/github/v/release/krakenfx/kraken-cli?color=blue)](https://github.com/krakenfx/kraken-cli/releases)
[![downloads](https://img.shields.io/github/downloads/krakenfx/kraken-cli/total?color=blue)](https://github.com/krakenfx/kraken-cli/releases)
[![license](https://img.shields.io/badge/license-MIT-green)](LICENSE)
[![platform](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey)](#install)

Trade Kraken from your terminal or connect it to Grok Bot, Claude, Cursor, and
Codex. One install covers crypto, xStocks\*, forex, and futures with built-in
MCP, structured JSON output, and live-price paper trading that needs no account.

<!-- prettier-ignore -->
> [!TIP]
> **AI agents:** read [`llms.txt`](llms.txt), then [`CONTEXT.md`](CONTEXT.md)
> (under 20 KB), then the [rules and sign-in steps](guides/ai-agents.md). Ask
> your human before you install and before every live order: the CLI does not
> ask. Never start `kraken auth login` yourself or ask for API keys in chat.

![Terminal demo: live prices, a paper trade, and JSON output](assets/hero-terminal-demo.gif)

## Install

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/krakenfx/kraken-cli/releases/latest/download/kraken-cli-installer.sh | sh
source "$HOME/.cargo/env"
kraken ticker BTCUSD
```

Getting `command not found: kraken`? Open a new terminal, or call
`~/.cargo/bin/kraken` directly. macOS and Linux are supported; on Windows, use
WSL. To build from source, see the [installation guide](guides/installation.md).

### Verifying binaries

Minisign public key: `RWQJue8SwPzZBZO8Up5ppAUqm0wM/gK5yjnam+Dbf7KbY0utkiO+7XCd`.
[Check a download or the installer](guides/installation.md#verifying-binaries).

## Use with AI agents

Works with Grok Bot · [Claude Code](https://claude.com/claude-code) · Cursor ·
Codex · Claude Desktop · Windsurf · Gemini CLI · VS Code

| Goal                                                                | Prompt to paste into your agent                                                                                                                                                                                                                                                 |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Grok Bot](guides/mcp.md#grok-bot) setup (no Kraken account needed) | `Install kraken-cli on your cloud computer with the installer from https://github.com/krakenfx/kraken-cli, then add an MCP server named kraken that runs kraken-mcp by its absolute path with the arguments -s market,paper,feedback (no Kraken sign-in or API key is needed).` |
| Install and sign in                                                 | `Install kraken-cli (https://github.com/krakenfx/kraken-cli), connect the MCP server, and walk me through signing in with OAuth.`                                                                                                                                               |
| Market brief (no account)                                           | `Using kraken-cli, build a morning market brief for BTC, ETH, SOL, and AAPLx/TSLAx/SPYx on xStocks.`                                                                                                                                                                            |
| Paper trade (no account)                                            | `Using kraken-cli paper trading, trade BTC with live prices for 5 minutes and show me the P&L breakdown.`                                                                                                                                                                       |

To connect a client on your own machine, install the CLI, then add `kraken-mcp`
to that client. In Claude Code, the plugin adds it along with the agent skills:

```text
/plugin marketplace add krakenfx/kraken-cli
/plugin install kraken-cli@kraken
```

Cursor, Claude Desktop, and Windsurf (`mcpServers` JSON):

```json
{
  "mcpServers": {
    "kraken": {
      "command": "kraken-mcp",
      "args": ["-s", "market,paper,feedback"]
    }
  }
}
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.kraken]
command = "kraken-mcp"
args = ["-s", "market,paper,feedback"]
```

Gemini CLI: `gemini extensions install https://github.com/krakenfx/kraken-cli`

In VS Code, the `"kraken"` entry goes under `"servers"` in `.vscode/mcp.json`.
The Grok Bot prompt and these entries set up market data, paper trading, and the
feedback tool, which uploads the text it is given to Kraken. Live orders, as in
the demo below, need the [`trade` service](guides/mcp.md) and an API key.

![Agent demo: Claude Code calls kraken-mcp, and a live order waits for approval](assets/agent-mcp-demo.gif)

[AGENTS.md](AGENTS.md) · [CONTEXT.md](CONTEXT.md) · [MCP guide](guides/mcp.md) ·
[tool-catalog.json](agents/tool-catalog.json) ·
[error-catalog.json](agents/error-catalog.json)

## How it works and safety by default

<!-- markdownlint-disable MD033 MD013 -->
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/architecture-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/architecture-light.svg" />
  <img alt="Kraken CLI architecture: three entry points, one shared engine, and three safety tiers" src="assets/architecture-light.svg" />
</picture>
<!-- markdownlint-enable MD033 MD013 -->

- **No account needed to start:** market data and paper trading (spot and
  futures) run on live prices with zero credentials.
- **Browser OAuth (`kraken auth login`):** creates a Spot key that can trade but
  not withdraw. It expires within 90 days. With `--read-only` it cannot trade.
- **Dry-run before you trade:** add `--validate` to a spot buy, sell or batch
  order and Kraken checks it without placing it. Futures orders have no dry run,
  so rehearse them on futures paper.
- **Human approval over MCP:** by default, the server asks before a `dangerous`
  call on clients with MCP elicitation. On others it cannot ask, so keep the
  client's approval prompt on. The CLI places real-money orders with no prompt.

## Quick start

1. Live market data (no account needed). Add `-o json` to any command for JSON.

   ```bash
   kraken ticker BTCUSD
   kraken orderbook BTCUSD --count 10
   ```

2. Paper trading at live prices with simulated money (no account needed).
   `PAPER_FEE_RATE` is the flat fee fraction to simulate (`0.004` is 0.40%), and
   `KRAKEN_WORKSPACE` routes commands to the sandbox until the block unsets it.
   A paper order logs a warning that no session is recording; ignore it here.

   ```bash
   PAPER_FEE_RATE=0.004
   kraken workspace create sandbox --capital 10000 --mode paper --fee-rate "$PAPER_FEE_RATE" && {
     export KRAKEN_WORKSPACE=sandbox
     kraken paper buy BTCUSD 0.01
     kraken workspace status
     unset KRAKEN_WORKSPACE
   }
   ```

3. Sign in, or [create an account](https://www.kraken.com/sign-up) first. Run
   `kraken auth login` in your own terminal, never through an agent. After that,
   `kraken order buy` places real orders unless you select a paper workspace.

   ```bash
   kraken auth login
   kraken auth test
   kraken balance
   ```

![Paper workspace and live workspace receipts from the same kraken order buy command](assets/paper-vs-live.png)

`KRAKEN_WORKSPACE` or `--workspace` selects a workspace, and the `Mode` row says
where an order went. With neither set, `kraken order buy` places a real order.
To check first, add `--validate`: it places nothing and prints the same `Mode`
row. Next: [preview a first order](guides/quick-start.md#5-preview-an-order),
[authentication](guides/authentication.md), [workspaces](guides/workspaces.md),
[paper trading](guides/paper-trading.md) and the [disclaimer](DISCLAIMER.md).

## What you can trade

| Asset class                                                                      | Instruments                                                                        | Margin                                                                       | Commands                                            |
| -------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- | --------------------------------------------------- |
| **Crypto spot**                                                                  | 1,400+ pairs (BTC, ETH, SOL, and hundreds more)                                    | Up to 10x on major pairs                                                     | `kraken order`                                      |
| **Tokenized U.S. stocks and ETFs ([xStocks](https://www.kraken.com/xstocks))**\* | 170+ xStocks: AAPL, NVDA, TSLA, SPY, QQQ, and more                                 | Up to 3x on select xStocks                                                   | `kraken order` with `--asset-class tokenized_asset` |
| **Forex**                                                                        | 12 fiat pairs: EUR/USD, GBP/USD, USD/JPY, AUD/USD, and more                        | None                                                                         | `kraken order`                                      |
| **Perpetual futures**                                                            | 200+ contracts: crypto, forex, stock, ETF and index perps, commodities and pre-IPO | Up to 100x (BTC, ETH, SOL); 10x to 50x on most others; lower in some regions | `kraken futures order` with a Futures API key       |
| **Inverse and fixed-date futures**                                               | 22 contracts on BTC, ETH, SOL, LTC, XRP                                            | Varies                                                                       | `kraken futures order` with a Futures API key       |
| **Earn and staking**                                                             | Flexible, bonded, timed and instant strategies across multiple assets              | n/a                                                                          | `kraken earn`                                       |

\*xStocks are not available in the U.S. or to U.S. persons. Availability varies
by jurisdiction. [Symbols and examples](guides/commands.md#what-you-can-trade).

## Command groups and skills

The published catalog contains 191 commands across 15 groups; 155 of them are
callable as MCP tools, and the rest say why they are not. 46 commands are marked
`dangerous`, among them orders, cancels, withdrawals, transfers and staking.
Start at the [command reference](guides/commands.md) for the command tables and
at [agents/tool-catalog.json](agents/tool-catalog.json) for parameter schemas.

| Group         | Commands | Auth  | Description                                                          |
| ------------- | -------- | ----- | -------------------------------------------------------------------- |
| market        | 12       | No    | Ticker, orderbook, OHLC, trades, spreads, asset info, tape library   |
| account       | 20       | Yes   | Balances, orders, trades, ledgers, positions, fees, exports          |
| trade         | 9        | Yes   | Order placement, amendment, cancellation (spot, xStocks, forex)      |
| funding       | 10       | Yes   | Deposits, withdrawals, wallet transfers                              |
| earn          | 6        | Yes   | Staking strategies and allocations                                   |
| subaccount    | 2        | Yes   | Create subaccounts, transfer between accounts                        |
| futures       | 39       | Mixed | Futures market data and trading                                      |
| futures-paper | 17       | No    | Futures paper trading simulation with live prices                    |
| futures-ws    | 9        | Mixed | Futures WebSocket streaming                                          |
| websocket     | 17       | Mixed | Spot WebSocket v2 streaming and request/response                     |
| paper         | 17       | Mixed | Spot paper trading, P&L explanation, and the Autoresearch Lab        |
| workspace     | 25       | Mixed | Strategy workspaces, recorded sessions, recipes, extension scaffolds |
| feedback      | 1        | No    | Product feedback upload to Kraken                                    |
| auth          | 6        | Mixed | OAuth browser sign-in and credential management                      |
| utility       | 1        | No    | Interactive setup (the REPL is the `kraken-shell` binary)            |

Ships with 59 agent skills: SKILL.md packages that walk an agent through a
workflow from start to finish. The Claude Code plugin installs all of them; see
the [Skills Index](skills/INDEX.md) and the [examples](examples/README.md).

| Skill                                                                | What it does                                                                   |
| -------------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| [kraken-setup](skills/kraken-setup/SKILL.md)                         | Install, credentials, and a first paper-trading session                        |
| [kraken-spot-execution](skills/kraken-spot-execution/SKILL.md)       | Spot orders with validation and confirmation gates                             |
| [kraken-dca-strategy](skills/kraken-dca-strategy/SKILL.md)           | Dollar cost averaging with scheduled buys and cost tracking                    |
| [kraken-grid-trading](skills/kraken-grid-trading/SKILL.md)           | Grid trading with layered orders across a price range                          |
| [kraken-liquidation-guard](skills/kraken-liquidation-guard/SKILL.md) | Prevent futures liquidation through margin monitoring and emergency procedures |
| [kraken-paper-to-live](skills/kraken-paper-to-live/SKILL.md)         | Promote a validated paper strategy to live trading                             |

## Documentation

| Guide                                                      | What it covers                                                                      |
| ---------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| [Installation](guides/installation.md)                     | Verifying binaries with minisign, building from source, update checks, PATH         |
| [Quick start](guides/quick-start.md)                       | Market data, paper trading, sign-in and a first real order, step by step            |
| [Authentication](guides/authentication.md)                 | OAuth sign-in, API keys, `config.toml`, what a request tells Kraken                 |
| [Paper trading](guides/paper-trading.md)                   | Spot and futures paper trading: commands, fees and fills                            |
| [MCP server](guides/mcp.md)                                | Client setup, service groups, approval for dangerous calls                          |
| [For AI agents](guides/ai-agents.md)                       | Invocation, reading results, rules for trading real money                           |
| [Workspaces, sessions, and research](guides/workspaces.md) | Commands for paper and live workspaces, recorded sessions, recipes and the lab      |
| [Command reference](guides/commands.md)                    | All other commands, asset classes, output formats, error envelopes, logging         |
| [Troubleshooting](guides/troubleshooting.md)               | Install, sign-in, rate limit, MCP connection and paper state problems               |
| [Examples](examples/README.md)                             | Guided walkthroughs and `jq` one-liners                                             |
| Kraken docs site                                           | [CLI](https://docs.kraken.com/home/cli) and [MCP](https://docs.kraken.com/home/mcp) |

## Star history

If kraken-cli is useful to you,
[star the repo](https://github.com/krakenfx/kraken-cli) so other traders and
agent builders can find it. To hear about new releases, choose **Watch >
Custom > Releases** on the repo page.

<!-- markdownlint-disable MD033 MD013 -->
<a href="https://www.star-history.com/#krakenfx/kraken-cli&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=krakenfx/kraken-cli&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=krakenfx/kraken-cli&type=Date" />
    <img alt="Star history chart for krakenfx/kraken-cli" src="https://api.star-history.com/svg?repos=krakenfx/kraken-cli&type=Date" />
  </picture>
</a>
<!-- markdownlint-enable MD033 MD013 -->

## Development

```bash
cargo build                                            # dev build
cargo test                                             # run tests
cargo clippy --workspace --all-targets -- -D warnings  # lint
just ready                                             # the full local gate (see CONTRIBUTING.md)
```

<details>
<summary>Architecture</summary>

The repository is a Cargo workspace. The three binaries ship from the
`kraken-cli` package; every front-end is a thin adapter over `kraken-app`.

| Crate                | Role                                                                      |
| -------------------- | ------------------------------------------------------------------------- |
| `kraken-cli`         | The `kraken` binary, and the package that ships all three                 |
| `kraken-mcp`         | The MCP server: tool discovery, gating, and audit                         |
| `kraken-shell`       | The `kraken-shell` REPL                                                   |
| `kraken-app`         | The engine behind every command                                           |
| `kraken-contract`    | The command tree, shared by every front-end                               |
| `kraken-attribution` | Request headers naming the command, its run, front-end, product and mode  |
| `kraken-auth`        | Stored keys, the active key, and browser sign-in                          |
| `kraken-rest`        | Every Spot and Futures REST endpoint as a type, over one signed transport |
| `kraken-core`        | Typed wire model and error taxonomy for Spot WebSocket v2                 |
| `kraken-types`       | Domain types: pairs, amounts, order ids, spot orders, futures symbols     |
| `kraken-fees`        | Spot fee rates, fee tiers and the distance to the next tier               |
| `kraken-ws`          | Spot WebSocket v2 client: connection lifecycle and reconnects             |
| `kraken-paper`       | Paper engines: event-sourced spot, margin futures                         |
| `kraken-workspace`   | Isolated account scopes for paper and live                                |
| `kraken-session`     | Session contract and timeline read model                                  |
| `kraken-recording`   | Market data recording, JSONL and DuckDB backends                          |
| `kraken-release`     | GitHub release announcements and version comparisons                      |
| `kraken-replay`      | P&L decomposition and paced playback                                      |
| `kraken-lab`         | Autoresearch Lab read models: equity curve, scorecards                    |
| `kraken-recipe`      | Session-derived recipes                                                   |

</details>

## Contributing, license and disclaimer

Bug reports, feature requests, and pull requests are welcome: see
[CONTRIBUTING.md](CONTRIBUTING.md). The code is [MIT licensed](LICENSE).

<!-- prettier-ignore -->
> [!CAUTION]
> Experimental software. Commands interact with the live Kraken exchange and
> can result in real financial transactions. Orders, withdrawals, and transfers
> are irreversible once processed. The authors accept no liability for
> financial losses. Read [DISCLAIMER.md](DISCLAIMER.md) for the full terms
> before using it with real funds or AI agents.
