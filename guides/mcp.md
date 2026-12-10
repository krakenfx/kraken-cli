# MCP server

`kraken-mcp` is a built-in
[Model Context Protocol](https://modelcontextprotocol.io/) server over stdio, so
MCP clients can call Kraken as tools without a subprocess wrapper. Tool calls
run through the same command path as CLI commands and inherit the same error
handling and rate-limit behavior.

<!-- prettier-ignore -->
> [!WARNING]
> MCP is local-first and designed for your own machine. Any agent connected to
> this MCP server uses the same configured Kraken account and API key
> permissions. Do not expose, tunnel, or share this server outside systems you
> control. Always use `https://` and `wss://` endpoints. Treat this integration
> as alpha and use least-privilege API keys. In Grok Bot, the server runs on a
> cloud computer: read [Grok Bot](#grok-bot) before a key goes there.

```bash
kraken-mcp                                          # default: market, account, paper, workspace, feedback
kraken-mcp -s market,account,paper,workspace,trade  # adds live spot trading
kraken-mcp -s all                                   # all services; dangerous calls need approval (see below)
kraken-mcp -s all --allow-dangerous                 # DANGER: no approval step; an agent can trade, withdraw and transfer
```

`-s all` serves all 155 MCP tools; the default services serve the subset in
their groups.

`kraken-mcp` signs with `KRAKEN_API_KEY` and `KRAKEN_API_SECRET` (and
`KRAKEN_FUTURES_API_KEY` and `KRAKEN_FUTURES_API_SECRET` for futures) when they
are set in the server's environment. Otherwise it signs with the active stored
key, including the OAuth sign-in key from `kraken auth login`, and reads that
key again on every call that can sign. When a stored sign-in key expires, calls
that need a key fail with an `auth` error, and a person runs `kraken auth login`
again. The `auth login`, `auth set`, `auth switch`, and `auth reset` commands
are not served over MCP.

A tool call cannot make the server read a local file unless you start it with
`--allow-local-files`, and then only a regular file. Without the flag, `@path`
on the futures batch tools and the `kraken_order_batch` file return
`validation`; pass a futures batch inline. `kraken_order_batch` has no inline
form, so it needs the flag.

## Approval for dangerous calls

Dangerous tools carry the `destructive_hint` annotation and include
`[DANGEROUS: requires human confirmation]` in the description. Unless you pass
`--allow-dangerous`, the server runs in guarded mode, whichever services you
load:

- On a client that supports MCP elicitation, the server puts each dangerous call
  to you and runs it only if you approve. A prompt that gets no answer within
  300 seconds fails closed.
- Inside a paper workspace, `order buy`, `order sell`, `order cancel` and
  `order cancel-all` fill on the simulator, so they drop both markers and run
  without approval. Every other dangerous tool stays gated there.
- `workspace create` with `mode: live` also asks for approval, because it
  allocates real money.

<!-- prettier-ignore -->
> [!WARNING]
> A client that cannot present an elicitation gets no prompt from the server.
> The call runs when the model sets `acknowledged=true` in its arguments. A
> model should set it only after its human approved that exact call, and on
> such a client your client's own tool-approval prompt is the only real check.
> Keep it turned on. In autonomous mode (`--allow-dangerous`), neither is asked
> for.

## Workspaces

The server's workspace is fixed when it starts. To run it inside one, create the
workspace first, for example with
`kraken workspace create sandbox --capital 10000 --mode paper --fee-rate 0.004`.
Then set `KRAKEN_WORKSPACE` in the server's `env` or add `--workspace <name>` to
its `args` as two elements:

```json
{
  "mcpServers": {
    "kraken": {
      "command": "kraken-mcp",
      "args": ["-s", "market,paper,feedback", "--workspace", "sandbox"]
    }
  }
}
```

The server does not start if that workspace does not exist. No tool takes a
`workspace` argument, so a tool call cannot switch the server to another one;
the `paper` and `workspace` tools that take a workspace `name`, such as
`kraken_paper_status`, act on the workspace they name. The server's instructions
name the workspace and its mode, or say there is none. With none, the `paper`
tools use the global paper account, which `kraken_paper_init` creates, and the
`order` tools address the real account.

## Grok Bot

`kraken-mcp` is a server that an MCP client starts with a command. Grok Bot's
[documentation](https://docs.grok.com/grok-bot/mcp) says that such a server runs
on the Bot's cloud computer and that every Bot on your account can use it. The
CLI has to be installed on that computer, even if it is already on your own
machine. Ask a Bot to install it and add the server:

```text
Install kraken-cli on your cloud computer with the installer from
https://github.com/krakenfx/kraken-cli, then add an MCP server named kraken that
runs kraken-mcp by its absolute path with the arguments -s market,paper,feedback
(no Kraken sign-in or API key is needed).
```

The Bot may ask you to approve the install command and the new server. To check
the setup, ask in your next message:
`Use the kraken tools to show me the BTC price.`

Market data, paper trades and the feedback tool need no Kraken account and no
API key. The feedback tool uploads the text it is given to Kraken (see
[Service groups](#service-groups)); leave `feedback` out of the arguments to
turn it off. All your Bots use the same global paper account (see
[Workspaces](#workspaces)).

Grok Bot's
[documentation](https://docs.grok.com/grok-bot/computer-and-apps#update-recover-or-reset-the-computer)
says that a computer update, **Recover** or **Reset** removes installed apps and
packages. If the Kraken tools then stop working, send the setup prompt again.

A key that `kraken auth login` saved on your own machine is not on the Bot's
computer. A Bot that you allow to run commands on your machine can use or copy
it. Grok Bot's documentation says that this permission is separate from the
approvals for work on the Bot's computer, so do not set it to **Always allow**.
Never paste an API key into a chat. If you store a key on the Bot's computer:

- That computer is hosted in the cloud and all your Bots share it, so every Bot
  can use the key, or a Kraken sign-in left in its browser. Sign out of Kraken
  there. To revoke the key, delete it where you manage API keys on kraken.com.
- The `-s` list and the server's approval prompt cover the MCP tools only. A Bot
  also has a command line on that computer, where the `kraken` command places
  real orders with no confirmation prompt.
- Do not count on the server's approval prompt (see
  [Approval for dangerous calls](#approval-for-dangerous-calls)). It needs MCP
  elicitation, and Grok Bot's documentation does not say whether a server
  started by a command gets it.
- Use a [least-privilege key](authentication.md#getting-api-keys) and keep
  **Auto-review** on in **Settings**. With it on, a model checks each action and
  most still run without asking you. So under **Custom rules** add **Ask first**
  rules for placing, changing and cancelling a Kraken order by any route. With
  it off, a Bot runs actions without checking them and those rules are not used.
- Orders and positions on Kraken can stay open when the CLI is removed, so check
  them yourself on kraken.com after a computer update, **Recover** or **Reset**.

## Claude Code

Install `kraken-cli` with the [one-liner](installation.md#one-liner) first,
because the plugin starts the `kraken-mcp` binary that the installer puts on
your PATH. Then install the plugin, which adds the MCP server and the agent
skills. Its server runs `market,paper,feedback`. To use the `balance` or live
`order` tools, enable the `account` or `trade` service respectively:

```text
/plugin marketplace add krakenfx/kraken-cli
/plugin install kraken-cli@kraken
```

Or add only the MCP server. The full path works even before `kraken-mcp` is on
your PATH:

```bash
claude mcp add kraken -- "$HOME/.cargo/bin/kraken-mcp" -s market,paper,feedback
```

If you set `CARGO_HOME`, use `$CARGO_HOME/bin/kraken-mcp` instead.

If you installed `kraken-cli` while Claude Code was running, quit Claude Code
and start it again from a new terminal window.

## Other MCP clients

Claude Desktop, Cursor, Windsurf, Gemini CLI and other clients that read
`mcpServers` JSON take this entry:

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

VS Code takes the same entry under a top-level `"servers"` key in
`.vscode/mcp.json`. Codex reads TOML in `~/.codex/config.toml`:

```toml
[mcp_servers.kraken]
command = "kraken-mcp"
args = ["-s", "market,paper,feedback"]
```

This set starts market data, paper trading, and the feedback tool, which uploads
the text it is given to Kraken (see [Service groups](#service-groups)). Paper
fills need no credentials. Copying Spot account fees needs Query Funds. Add
`account` to read your balances and orders, and `workspace` for paper
workspaces. For live trading, use `market,account,paper,workspace,trade` with a
least-privilege API key. If the client shows "Failed to connect", set `command`
to the full path that `command -v kraken-mcp` prints.

Gemini CLI users can install directly:
`gemini extensions install https://github.com/krakenfx/kraken-cli`

## Service groups

| Service       | Auth  | Risk                                                                                                                                                                              |
| ------------- | ----- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| market        | No    | None                                                                                                                                                                              |
| account       | Yes   | Read-only, except `export-report`, `export-retrieve` and `export-delete` (dangerous)                                                                                              |
| trade         | Yes   | Orders (dangerous)                                                                                                                                                                |
| funding       | Yes   | Withdrawals, withdrawal cancel, wallet transfers, and deposit addresses (dangerous)                                                                                               |
| earn          | Yes   | Staking (dangerous)                                                                                                                                                               |
| subaccount    | Yes   | Creating subaccounts and transfers (dangerous)                                                                                                                                    |
| futures       | Mixed | Orders, cancels, transfers, and leverage/PnL/subaccount settings (dangerous)                                                                                                      |
| futures-paper | No    | None (simulation)                                                                                                                                                                 |
| paper         | Mixed | `fee_rates_from` on `init` or `reset` signs a `TradeVolume` read. Reset requires approval. In a live workspace, `status` and `balance` read the real account.                     |
| workspace     | Mixed | `reset`, `promote` and `create --mode live` require approval. The live workspace allocates real capital. `fee_rates_from` on paper `create` or `reset` signs a `TradeVolume` read |
| feedback      | No    | Uploads the text it is given to Kraken (see below)                                                                                                                                |
| auth          | Mixed | Read-only                                                                                                                                                                         |

Both services need a Spot key with Query Funds for `fee_rates_from`, even when
the `account` service is disabled. A missing key or missing permission returns
`auth`. Live workspaces use the same approval rules as the real account.

Default: `market,account,paper,workspace,feedback`. The `feedback` tool calls
the same upload path as `kraken feedback`. It sends the text you give it (at
most 8192 bytes after trimming), the feedback type, the optional `--llm-model`
value, the CLI version, the OS and architecture, the detected agent client, a
stable install ID, a random event ID and a timestamp to
`https://cli-feedback.kraken.com/v1/feedback` over HTTPS, with the command
headers in
[What a request tells Kraken](authentication.md#what-a-request-tells-kraken)
unless `--no-attribution` is set. Do not put secrets or personal data in it.
Over MCP the tool takes the text inline; `--input-file` is command-line only. A
failed upload fails the command and is not retried. Drop `feedback` from `-s` to
turn the tool off, especially for an agent that reads untrusted input. The
streaming groups (`websocket`, `futures-ws`) and `utility` (the setup wizard)
are not served over MCP.
