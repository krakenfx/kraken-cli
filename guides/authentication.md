# Authentication

There are two ways to give the CLI a key:
[sign in with OAuth](#sign-in-with-oauth), or
[create an API key yourself](#api-keys--configuration).

## Sign in with OAuth

`kraken auth login` signs you in with OAuth. You approve access on Kraken's own
sign-in page, and the CLI creates and saves a restricted Spot API key for you.
You skip the API settings page and the copy and paste.

```bash
kraken auth login
```

### What the key can do

- It can query balances, place, amend and cancel orders, read trades and ledger
  entries, use deposits and Earn, request exports, and open authenticated
  WebSocket streams.
- It has no withdrawal rights.
- It covers Spot only: spot crypto, xStocks and forex. Futures commands still
  use their own key (see [API keys & configuration](#api-keys--configuration)).
- It expires after 90 days. `--valid-for` sets a shorter life, from 1 minute up
  to 90 days.

| Option                   | What it does                                                                                          |
| ------------------------ | ----------------------------------------------------------------------------------------------------- |
| `--read-only`            | Creates a key that can read balances, orders, trades, and ledger entries, but cannot trade.           |
| `--valid-for <DURATION>` | Sets how long the key stays valid, for example `30d` or `12h`. The default and the maximum are `90d`. |
| `--no-browser`           | Prints the sign-in URL without opening a browser.                                                     |

```bash
kraken auth login --read-only --valid-for 30d
```

You have 5 minutes to approve in the browser. After that the command stops with
a `timeout` error, and you run it again.

<details>
<summary>What happens when you sign in</summary>

1. You run `kraken auth login` in a terminal. It refuses to run without one.
2. The CLI starts a listener on your own machine, on the first free port from
   27461 to 27463, and opens Kraken's sign-in page in your browser. If all three
   ports are busy, sign-in fails.
3. You sign in on Kraken and approve access.
4. Kraken sends your browser back to `http://localhost:<port>/callback` with a
   one-time code.
5. The CLI exchanges the code for permission to create a key. This is a standard
   OAuth authorization-code flow with PKCE (S256). The CLI is a public OAuth
   client, so there is no client secret.
6. The CLI creates a restricted Spot API key and saves it to `config.toml`,
   which is created with `0600` permissions.
7. If you already had a sign-in key, the new one replaces it and the CLI deletes
   the old one. Anything still signing with the old key stops working. If the
   delete fails, the old key stays on your account until it expires.

</details>

### Signing in over SSH

Forward the three callback ports, then ask the CLI to print the sign-in URL and
open it on your own machine. The listener takes the first free port of the
three, so forward all of them.

```bash
# On your own machine: connect with the callback ports forwarded.
ssh -L 27461:localhost:27461 -L 27462:localhost:27462 -L 27463:localhost:27463 <host>

# On the remote machine: print the sign-in URL, then open it on your own machine.
kraken auth login --no-browser
```

### Checking, switching, and removing keys

```bash
kraken auth show              # which key is in use, and whether a flag or env var overrides it (alias: auth status)
kraken auth test              # checks the key in use against your account
kraken auth switch sign-in    # signs requests with the OAuth sign-in key
kraken auth switch api-key    # signs requests with the key from `kraken auth set` or `kraken setup`
kraken auth reset             # deletes every stored key from config.toml; revokes nothing on Kraken
```

Your config can hold a sign-in key and an API key at the same time.
[Credential resolution](#credential-resolution) explains which one signs.

`auth reset` deletes every stored key from `config.toml`: the API key, the
sign-in key, and the Futures key. It revokes nothing on Kraken, so the sign-in
key keeps working until it expires. To revoke it at once, delete it where you
manage API keys on kraken.com. An older release ignores the sign-in key and can
drop it from `config.toml`, so delete the key in the Kraken UI before you
downgrade.

### Using OAuth with AI agents

OAuth sign-in is for a person at a terminal. `kraken auth login` refuses to run
without one, the catalog marks it `dangerous`, and the MCP server does not serve
it. An agent can't start it and should never try.

A person signs in once, and the agent reuses the key:

1. A person runs `kraken auth login` once, in their own terminal.
2. The agent calls commands as usual, for example
   `kraken balance -o json 2>/dev/null`. The CLI signs with the stored OAuth
   key.
3. A key from a flag or an environment variable wins over the stored key.
4. When the sign-in key expires, calls that need a key return an `auth` error
   envelope. The CLI does not fall back to another stored key. Tell the person
   to run `kraken auth login` again.

## API keys & configuration

Authenticated commands (trading, balances, order management) need a Kraken API
key pair. Public market data and paper trades work without credentials. Copying
account fees with `--fee-rates-from PAIR` requires a Spot key with Query Funds.

The easiest way to get a key is [OAuth sign-in](#sign-in-with-oauth). Create one
by hand when you need a Futures key, specific permissions, or credentials for
automation.

### Getting API keys

**Spot** (covers trading, balances, funding, earn, subaccounts): **Settings >
API** on kraken.com. Step-by-step guide:
[How to create a spot API key](https://support.kraken.com/articles/360000919966-how-to-create-an-api-key).

**Futures** (only for `kraken futures` commands):
[sign in to Kraken Futures](https://www.kraken.com/login-futures), then go to
**Settings > Create Key**. Full guide:
[How to create a Futures API key](https://support.kraken.com/articles/360022839451-how-to-create-an-api-key-for-kraken-derivatives).
Kraken Futures shows the key page only once your account is eligible for
futures, which depends on your country or US state. Until then,
[futures paper trading](paper-trading.md#futures-paper-trading) needs no key.
`kraken auth test` checks a Futures key from the environment or `config.toml`
too.

Grant the minimum permissions your workflow needs:

- Read-only monitoring: "Query Funds" and "Query Open Orders & Trades" cover
  balances and open orders. Add "Query Closed Orders & Trades" for trade history
  and "Query Ledger Entries" for ledgers.
- Trading: add the permissions to create, modify, cancel and close orders.
- Leave withdrawal permission off unless a script needs to withdraw.

### Store a key you created

`kraken setup` is an interactive wizard. It asks for your Spot key and,
optionally, a Futures key. Run it in a normal terminal, because it reads your
input.

`kraken auth set` stores a key without asking you to type it. It always needs a
Spot key and its secret. Pass the secret on stdin or from a file so it stays out
of your shell history and process list, and add the Futures flags to store a
Futures key in the same call:

```bash
kraken auth set --api-key <YOUR_KEY> --api-secret-stdin
kraken auth set --api-key <YOUR_KEY> --api-secret-file ~/kraken-secret.txt \
  --futures-api-key <FUTURES_KEY> --futures-api-secret-file ~/kraken-futures-secret.txt
```

Delete the secret files once the keys are stored. `kraken setup` and
`kraken auth set` write the same API key slot. If a working sign-in key is
already active, the CLI asks which key to use in a terminal and keeps the active
key in a script. To add only a Futures key and keep your sign-in key, use the
Futures environment variables or the `config.toml` fields below.

### Environment variables (recommended for agents and automation)

```bash
export KRAKEN_API_KEY="your-key"
export KRAKEN_API_SECRET="your-secret"
export KRAKEN_FUTURES_API_KEY="your-futures-key"       # optional
export KRAKEN_FUTURES_API_SECRET="your-futures-secret"  # optional
```

Set them in the environment that the agent or script starts from. A secrets
manager keeps the secret out of your shell history, for example
`export KRAKEN_API_SECRET="$(op read 'op://Private/Kraken/secret')"` with the
1Password CLI. An agent that is already running won't see variables you export
afterwards. Never paste API keys into an AI chat.

### Config file

Credentials live in `~/.config/kraken/config.toml` (Linux) or
`~/Library/Application Support/kraken/config.toml` (macOS):

```toml
[auth]
api_key = "your-api-key"
api_secret = "your-api-secret"
futures_api_key = "your-futures-key"         # optional
futures_api_secret = "your-futures-secret"   # optional
```

### Credential resolution

Highest precedence first:

1. Command-line flags (`--api-key`, `--api-secret`). Spot and Futures commands
   share this pair.
2. Environment variables: `KRAKEN_API_KEY` and `KRAKEN_API_SECRET` for Spot,
   `KRAKEN_FUTURES_API_KEY` and `KRAKEN_FUTURES_API_SECRET` for Futures.
3. The stored key in `config.toml`. For Spot that is the active one of the API
   key (from `kraken auth set` or `kraken setup`) and the OAuth sign-in key
   (from `kraken auth login`).

Which stored Spot key is active:

| Situation                                                            | Active key                                                          |
| -------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Only one key is stored                                               | That key                                                            |
| Both are stored and you never chose                                  | The API key                                                         |
| You store a new key while another key is active and working          | In a terminal the CLI asks you; in a script it keeps the active key |
| The active key has expired or is missing when you store a new one    | The new key, without a prompt                                       |
| You run `kraken auth switch api-key` or `kraken auth switch sign-in` | The key you chose                                                   |

The CLI changes the active key only when you choose one, or when you store a new
key while the active one is expired or missing. It never falls back to the other
key: an expired sign-in key stays active and fails with an `auth` error until
you sign in again or run `kraken auth switch api-key`. `kraken auth show` tells
you which key is in use.

### Security

- The config file is created with `0600` permissions (owner read/write only).
- Secrets are never logged, printed, or included in error messages.
- Use `--api-secret-stdin` or `--api-secret-file` instead of `--api-secret` to
  keep secrets out of process listings.
- For automation, prefer environment variables over command-line flags.

### What a request tells Kraken

Every request names the CLI's version, the agent running it (`claude`, `cursor`,
... or `direct`) and a random ID made once per install. It also names the
command that sent it:

| Header                   | Value                                                                                                 |
| ------------------------ | ----------------------------------------------------------------------------------------------------- |
| `X-Kraken-Command`       | The command's tool name in `agents/tool-catalog.json`: `kraken_order_buy`                             |
| `X-Kraken-Product`       | `spot` or `futures`                                                                                   |
| `X-Kraken-Mode`          | `live` or `paper`, the account the command acts on; left out when the active workspace can't be read  |
| `X-Kraken-Invocation-Id` | A random ID per command run (a `kraken` run, a shell line or a tool call), shared by all its requests |
| `X-Kraken-Front-End`     | `cli`, `shell` or `mcp`: whether `kraken`, `kraken-shell` or `kraken-mcp` ran it                      |
| `X-Kraken-Mcp-Client`    | `kraken-mcp` only: the name the MCP client gave itself, lowercased, such as `claude-code`             |

A signed request is always `live`. No header carries a command's arguments: no
pairs, amounts or addresses. Pass `--no-attribution` or set
`KRAKEN_NO_ATTRIBUTION=1` to send the version, agent and install ID only.

<details>
<summary>Advanced: API endpoint overrides</summary>

| Variable                   | Default                                         | Description                           |
| -------------------------- | ----------------------------------------------- | ------------------------------------- |
| `KRAKEN_SPOT_URL`          | `https://api.kraken.com`                        | Spot REST API base URL                |
| `KRAKEN_FUTURES_URL`       | `https://futures.kraken.com/derivatives/api/v3` | Futures REST API base URL             |
| `KRAKEN_WS_PUBLIC_URL`     | `wss://ws.kraken.com/v2`                        | Public WebSocket endpoint             |
| `KRAKEN_WS_AUTH_URL`       | `wss://ws-auth.kraken.com/v2`                   | Authenticated Spot WebSocket endpoint |
| `KRAKEN_WS_L3_URL`         | `wss://ws-l3.kraken.com/v2`                     | Level 3 order book WebSocket endpoint |
| `KRAKEN_FUTURES_WS_URL`    | `wss://futures.kraken.com/ws/v1`                | Futures WebSocket endpoint            |
| `KRAKEN_FEEDBACK_ENDPOINT` | `https://cli-feedback.kraken.com/v1/feedback`   | Product feedback ingest URL           |

Resolution: CLI flag (`--api-url`, `--futures-url`, `--ws-public-url`,
`--ws-auth-url`, `--ws-l3-url`, `--ws-futures-url`) > environment variable >
default. The hidden `--feedback-endpoint` flag sets the feedback URL and wins
over `KRAKEN_FEEDBACK_ENDPOINT`. Every override must use `https://` or `wss://`
and point at a Kraken host. `KRAKEN_DANGER_ALLOW_ANY_URL_HOST=1`
(`--danger-allow-any-url-host`) lifts the host check, and for
`KRAKEN_FEEDBACK_ENDPOINT` it also allows `http://`. Use it for local testing
only.

</details>
