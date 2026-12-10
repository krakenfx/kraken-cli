# Troubleshooting

**`command not found: kraken` after install**

The installer puts the binaries in `~/.cargo/bin` (or `$CARGO_HOME/bin`). Open a
new terminal, or restart your agent. To run it right now, use the full path:
`~/.cargo/bin/kraken --version` (or `$CARGO_HOME/bin/kraken --version`).

**macOS blocks the binary ("Apple could not verify")**

This only affects binaries downloaded with a web browser. The
[one-liner install](installation.md#one-liner) is not affected. In the folder
where you unpacked the download, remove the quarantine flag:

```bash
xattr -d com.apple.quarantine kraken kraken-mcp kraken-shell
```

**"EAPI:Invalid key" or authentication errors**

Check that `KRAKEN_API_KEY` and `KRAKEN_API_SECRET` are set correctly. Keys are
case-sensitive. Verify the API key has the required permissions for the command
(Query Funds for `balance`, Modify Orders for `order buy`, etc.). If you signed
in with OAuth, run `kraken auth show` to see which key is in use. A flag or an
environment variable overrides the stored key.

**Futures commands fail after OAuth sign-in**

The sign-in key covers Spot only. Create a Futures key (see
[Getting API keys](authentication.md#getting-api-keys)), then set
`KRAKEN_FUTURES_API_KEY` and `KRAKEN_FUTURES_API_SECRET`, or add
`futures_api_key` and `futures_api_secret` to `config.toml`. `kraken setup` and
`kraken auth set` can store it too, but both also need a Spot API key.

**An order went to the paper account**

`KRAKEN_WORKSPACE` is still set from a paper example, so `kraken order buy` and
`kraken balance` act on that workspace. Run `unset KRAKEN_WORKSPACE`, or check
the `Mode` row (`mode` in JSON) before you trade.

**`kraken auth login` needs a terminal**

Run it yourself in a terminal window. It refuses to run from a script or an
agent.

**Browser sign-in times out**

You have 5 minutes to approve in the browser. An unfinished sign-in ends with a
`timeout` error. Run `kraken auth login` again and approve access in time. Over
SSH, forward the callback ports and use `--no-browser` (see
[Signing in over SSH](authentication.md#signing-in-over-ssh)).

**Rate limit errors**

The CLI does not pre-throttle or retry rate-limited requests. The Kraken API
server enforces rate limits, and the CLI returns the error immediately with a
`suggestion` and a `docs_url` for the relevant Kraken documentation. If
`verify_first` is true, check the original write's state before any retry.
Otherwise, follow the suggestion to adjust request frequency. For sustained
high-frequency use, prefer WebSocket streaming over REST polling.

**"Failed to connect" or "No tools found" in MCP client**

The client cannot find `kraken-mcp` on its PATH. Quit the client and start it
again from a new terminal window, or set `command` to the absolute path that
`command -v kraken-mcp` prints in a new terminal. Most clients start the server
without a shell, so `~` and `$CARGO_HOME` stay unexpanded. If `kraken-mcp` is
missing, run the [one-liner](installation.md#one-liner) again: older releases
installed `kraken` only. Run `~/.cargo/bin/kraken-mcp -s market` (or the
`$CARGO_HOME` path) in a terminal to confirm the server starts; it prints one
`server_start` line, then waits for a client. Stop it with Ctrl-C. Check that
your client configuration matches the format in the
[MCP server](mcp.md#other-mcp-clients) guide. If the entry sets
`KRAKEN_WORKSPACE` or `--workspace`, that workspace must already exist: the
server exits at startup when it does not (see [Workspaces](mcp.md#workspaces)).

**The Kraken tools are missing or stop working in Grok Bot**

The CLI has to be installed on the Bot's cloud computer, even if it is already
on your own machine. Grok Bot's
[documentation](https://docs.grok.com/grok-bot/computer-and-apps#update-recover-or-reset-the-computer)
says that a computer update, **Recover** or **Reset** removes installed apps and
packages. To install the CLI on that computer, send the setup prompt in the
[MCP guide](mcp.md#grok-bot). Orders and positions on Kraken can stay open while
the CLI is gone, so check them yourself on kraken.com. On a team account, an
admin's MCP policy can block the `kraken` server.

**Spot paper trading state errors**

`Workspace '<NAME>' not found` means the paper account needs initialization. Use
`kraken paper init <NAME> --fee-rate "$PAPER_FEE_RATE"`. To start an existing
account over, run `kraken paper reset --yes`, after stopping any recording
session with `kraken session stop`. A `malformed log line` error means the
journal itself is damaged, and reset cannot read it either: move that
workspace's `journal.jsonl` aside (in
`~/Library/Application Support/kraken/workspaces/<NAME>/` on macOS,
`~/.config/kraken/workspaces/<NAME>/` on Linux), then run
`kraken paper reset --yes`.

**Futures paper trading state errors**

A `futures_state.json` written by 0.4.x or 0.5.x is read on first use, open
orders and positions included. A trailing stop in it that live Kraken refuses, a
percent deviation outside 0.1 to 50 or a sell deviation that leaves no positive
stop price, is cancelled and recorded as `order_cancelled` in `history`. When
the file cannot be read, or is in a format this build does not know, set
`FUTURES_PAPER_FEE_RATE` to the Futures fee fraction to use for the replacement
account. `kraken futures paper reset --fee-rate "$FUTURES_PAPER_FEE_RATE"` (with
no workspace selected) replaces it with a fresh account and loses the old one;
if it refuses the stored balance, pass `--balance`. Copy `futures_state.json`
from the `paper/` folder of your config directory
(`~/Library/Application Support/kraken/paper/` on macOS,
`~/.config/kraken/paper/` on Linux) before a reset, an upgrade or a downgrade.
Spot and futures paper states are independent.
