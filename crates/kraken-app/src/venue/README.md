# venue

The venue is the only path from a command to Kraken. It builds each exchange
client and owns the configuration of each client.

## Pattern

Facade ([refactoring.guru](https://refactoring.guru/design-patterns/facade)).
Commands call `ctx.venues`. They do not build a client, and they do not see
which backend serves a call. The venue uses concrete structs. It has no backend
trait, because each method selects its backend in code.

## Architecture

```text
  flags, env vars
              |
              v
  cli.rs      reads and validates each value; a REPL line
              inherits what it did not type from its session
              |
              |  VenueConfig: TLS, URL host policy, endpoints, sign-in
              |  settings, feedback endpoint, key tiers, OTP, WS reconnect
              |  + stored keys, client identity (passed in by the front-end)
              v
  +---------------------------------------------------------------+
  |  Venues  (Facade)                     built by resolve()      |
  |                                                               |
  |  spot()    market  account  trade  funding  earn  subaccounts |
  |  futures() market  account  trade  funding  subaccounts       |
  |  spot_stream()  spot_requests()  futures_feed()  WS clients   |
  |  login_client()  feedback()   sign-in and feedback clients    |
  +---------------------------------------------------------------+
        ^                                   |
        |  call a venue method              |  only the venue names these
        |                                   v
    commands                kraken-rest  kraken-ws
                            (next: kraken-api-sdk)
                                            |
                                            v
                              Kraken APIs, sign-in, feedback
```

## Rules

- Only `cli.rs` reads flags and env vars, and it alone decides what a REPL line
  inherits from its session. The venue gets values that are already validated,
  except the sign-in page and the feedback endpoint: each is checked when its
  one command (`auth login`, `feedback`) runs, so a bad value breaks only that
  command.
- The front-end passes in the stored keys and the client identity, so a test
  passes its own. The venue ranks each key with `kraken_auth::KeyTiers`.
- The venue owns all endpoints (the sign-in page and the feedback ingest
  included), the sign-in settings, keys, the OTP, the TLS policy, the WS
  reconnect schedule and the client identity. `AppContext` keeps no client
  configuration.
- A command calls a venue method. A command does not build a client: the venue
  hands out each WS client ready, its token source or challenge signer,
  handshake headers and reconnect policy in place. A socket that authenticates
  carries the signed request attribution, as a signed REST request does.
- A reply renders its own table from its typed fields, in the `tables.rs` beside
  the namespace that returns it. A command passes the reply to
  `CommandOutput::own_table` and never names its type.
- A method selects its backend before it sends a request. It does not try a
  second backend after a failure, because an order can then execute two times.
- No file outside `venue/` reaches a REST client directly. The test
  `nothing_outside_the_venue_reaches_rest_raw` fails when one does.

## Move to the SDK

The methods move from kraken-rest to `kraken-api-sdk` one at a time. A method
keeps its signature, so the commands do not change, and its reply's table moves
with it. A call that the SDK cannot make yet stays on kraken-rest.

## Files

- `factory.rs`: `VenueConfig` and its `TlsPolicy`, `Venues::resolve`, the WS,
  sign-in and feedback clients, and request attribution.
- `endpoints.rs`: the REST and WS endpoints of each client, and the production
  URLs that the URL policy trusts.
- `oauth.rs`: the sign-in settings, and the page, client ID and TLS a sign-in
  needs.
- `feedback.rs`: the feedback upload and the ingest's replies.
- `spot/`: the Spot namespaces, one for each family of calls, and the tables of
  the market and account replies.
- `futures/`: the Futures namespaces and the tables of their replies. Both
  engines' namespaces sign through one generic `Venue::sign`.
- `rest_bridge.rs`: conversions from command arguments to REST requests that
  more than one namespace sends. A conversion one namespace sends lives beside
  it.
- `rest_error.rs`: the REST backend's failures as published error categories.
  Venue methods return `crate::errors::Result`.
- `feed_error.rs`: the futures feed's failures as published error categories.
- `ws_token.rs`: the Spot WS token source, a signed `GetWebSocketsToken`.
- `futures_ws.rs`: which feed a `futures ws` command streams, and the challenge
  signer its private feeds subscribe with.
- `spot/market.rs`, `futures/market.rs`: also the market ports of the paper
  engines, live prices only. Whether a scope prices live or from a replayed tape
  is the paper commands' choice.
