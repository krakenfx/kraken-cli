---
name: kraken-risk-operations
version: 1.0.0
description: "Operational risk controls for live agent trading sessions."
metadata:
  kraken_cli_version: "0.6.0"
  openclaw:
    category: "finance"
  requires:
    bins: ["kraken"]
---

# kraken-risk-operations

Once per session for each distinct `metadata.kraken_cli_version`, pass this skill's stamp to `kraken whats-new --skill-cli-version <version>` or to `kraken_whats_new` as `skill_cli_version`. If the option is unavailable, compare the stamp with `kraken --version` or MCP `serverInfo.version`.

Use this skill to reduce live-trading risk during automation.

## Pre-Flight Checklist

1. Confirm intended environment (paper vs live).
2. Confirm pair, side, volume, and order type.
3. Validate payload with `--validate`.
4. Enable a dead-man switch for unattended sessions.

## Live Session Safety Commands

Dead-man switch:

```bash
kraken order cancel-after 60 -o json 2>/dev/null
```

Mass cancel. `--yes` skips the CLI prompt, so pass it only after the user approves:

```bash
kraken order cancel-all --yes -o json 2>/dev/null
kraken futures cancel-all --yes -o json 2>/dev/null
```

Position visibility:

```bash
kraken open-orders -o json 2>/dev/null
kraken positions -o json 2>/dev/null
kraken futures positions -o json 2>/dev/null
```

## Failure Handling

`verify_first: true` on any category wins over `retryable`: see Error Routing in `kraken-shared`.

- `network`: exponential backoff retry; if `verify_first` is `true`, check order or transfer state first
- `rate_limit`: read `suggestion` and `docs_url` fields, reduce call frequency or switch to WebSocket
- `auth`: stop and refresh credentials
- `validation`: fix the request before retrying.
- `api`: when a read returns `retryable: true`, retry after a delay and increase it on successive failures. For `non_ecp`, stop and show the message to the user. Do not retry the order or change its pair. For `margin_pool_unavailable`, wait before sending the same order again. For other recognized codes, follow the matching section in `kraken-error-recovery`. For an unclassified refusal, fix the request using the message. Do not resend it unchanged.

## Hard Rules

- All cancel and cancel-all operations are dangerous. Require explicit human approval before executing.
- Dead-man switch (`cancel-after`) is also dangerous; confirm the timeout value with the user.
- Never execute mass-cancel without verifying which orders and positions are open first.
- If you hit a mismatch between what you are trying to do and the CLI's interface or responses — including a mismatch between this skill and the installed CLI version's contract — feel free to submit feedback with `kraken feedback`.
