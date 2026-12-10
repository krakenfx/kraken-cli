# Quick start

Steps 1 and 2 need no account. To trade real money you need a verified Kraken
account with funds in it; you can
[create one on kraken.com](https://www.kraken.com/sign-up).

## 1. Look at the market

Public market data needs no credentials, so nothing here can touch an account.

```bash
kraken ticker BTCUSD
kraken orderbook BTCUSD --count 10
kraken ohlc BTCUSD --interval 60
```

Output is a table. `ticker` shows the pair name Kraken returns, so `BTCUSD`
appears as `XXBTZUSD`. Add `-o json` to any command for JSON. REST commands
accept `BTCUSD`, `BTC/USD` or `XBTUSD`; the examples for streaming commands
(`ws`, `record`, `session`) use `BTC/USD`.

## 2. Practice with paper trading

Set `PAPER_FEE_RATE` to the flat fee fraction you want to simulate, for example
`PAPER_FEE_RATE=0.004` for 0.40%.

```bash
kraken workspace create sandbox --capital 10000 --mode paper --fee-rate "$PAPER_FEE_RATE" && {
  export KRAKEN_WORKSPACE=sandbox
  kraken paper buy BTCUSD 0.01
  kraken workspace status
  unset KRAKEN_WORKSPACE
}
```

Paper orders fill at live prices with simulated money. `paper buy` may log a
warning that no session is recording; you can ignore it here.

While `KRAKEN_WORKSPACE` names a paper workspace, `kraken order buy` and
`kraken balance` act on the simulated account as well. The example unsets it so
the next steps reach your real account. [Paper trading](paper-trading.md) covers
the rest.

## 3. Sign in

```bash
kraken auth login
kraken auth test
```

`kraken auth login` opens Kraken's sign-in page in your browser. Sign in,
approve access, and the CLI saves a Spot API key for you. The key covers spot
crypto, xStocks and forex, can't withdraw funds, and expires after 90 days. Run
it yourself in an interactive terminal: it refuses to run from a script, a CI
job or an AI agent's shell. `kraken auth test` checks the saved key against your
account. [Sign in with OAuth](authentication.md#sign-in-with-oauth) covers each
step.

- Trading futures? The sign-in key is Spot only. Create a Futures key and set
  `KRAKEN_FUTURES_API_KEY` and `KRAKEN_FUTURES_API_SECRET`, or add it to
  `config.toml` (see
  [API keys & configuration](authentication.md#api-keys--configuration)).
- Prefer a key you created yourself? Run `kraken setup` in a terminal, or store
  it with [`kraken auth set`](authentication.md#store-a-key-you-created).
- Using an AI agent? Sign in in your own terminal, and any agent that you allow
  to run commands on this machine, a [Grok Bot](mcp.md#grok-bot) included, can
  use the stored key. The CLI that a Bot installs on its cloud computer does not
  have that key. Never paste an API key into an AI chat.

## 4. Check your account

```bash
kraken balance
kraken open-orders
```

Balance empty? Fund the account on kraken.com, or list your deposit options with
`kraken deposit methods USD`.

## 5. Preview an order

```bash
kraken ticker BTCUSD
kraken order buy BTCUSD --spend 20 --type market --validate
```

`--spend 20` sizes the buy for a budget of 20 USD including the fee.
`--validate` asks Kraken to check the order without placing it. The `Mode` row
of the preview says where the order would go: `[LIVE] Real Money`, or
`[PAPER] Simulated Trading` when a paper workspace is selected. To buy a
specific quantity of BTC at a limit price, give the base volume:

```bash
kraken order buy BTCUSD 0.0005 --type limit --price 75000 --validate
```

Spot orders default to `--type limit`. A base-volume order needs `--price`. A
`--spend` buy without a price sets its limit at the quoted ask. A post-only buy
(`--oflags post`) requires an explicit limit price. To see the smallest order a
pair accepts, run `kraken pairs --pair BTCUSD -o json` and read `ordermin` (base
volume) and `costmin` (quote cost).

A limit buy with `--spend` caps the total debit including fees across partial
fills. Kraken rounds each fill's cost and fee separately. When a base lot costs
less than the smallest quote-currency unit booked to the ledger, the rounding
reserve can leave much of the budget unused. Preview the volume and estimated
total with `kraken fees BTCUSD --spend 20 --price 75000`.

## 6. Place your first order

Drop `--validate`. This places a real order with real money, and there is no
confirmation prompt: it goes to Kraken when you press Enter. Check that
`printenv KRAKEN_WORKSPACE` prints nothing first, so the order reaches your real
account:

```bash
kraken order buy BTCUSD --spend 20 --type market
```

The receipt starts with `Mode  [LIVE] Real Money` and shows the order ID, which
is Kraken's transaction ID. With `-o json`, check that `mode` is `"live"` and
read `order_id`. Then check it:

```bash
kraken query-orders <ORDER_ID>     # status "closed" means it filled
kraken balance
```

A limit order that hasn't filled stays open; cancel it with
`kraken order cancel <ORDER_ID>`.

Futures orders use `kraken futures order buy` and `sell` with your Futures key.
They have no `--validate`, so rehearse them with
[futures paper trading](paper-trading.md#futures-paper-trading) first. Sizes are
in contracts: one `PF_XBTUSD` contract is 1 BTC.
