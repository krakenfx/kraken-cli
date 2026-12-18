# Optional: token repository alerts with lost-code-cex-alerts

This walkthrough is optional and does not change or depend on `kraken-cli`.
It shows how a Python script can watch the public GitHub repositories behind
listed tokens for lost-code and codebase-change events, using the MIT-licensed,
standard-library-only
[lost-code-cex-alerts](https://github.com/fitzyracing1/lost-code-cex-alerts)
library (not affiliated with Kraken).

It only sends HTTP GET requests to the public GitHub API. Alerts are factual
observations of public repositories and are informational only, not financial
or trading advice.

## Install

```bash
pip install lost-code-cex-alerts
```

## Script

Save as `token_code_alerts.py`:

```python
import json
import os

from lost_code_cex_alerts import CexCodeWatcher, JsonFileStateStore

STATE_PATH = os.getenv("TOKEN_CODE_ALERTS_STATE", "token_code_alerts_state.json")


def internal_message(alert):
    """Stand-in for an internal routing step (Slack, Teams, ticket, email)."""
    print("[%s] %s %s: %s" % (alert.severity, alert.symbol, alert.event_type, alert.title))


def main():
    watcher = CexCodeWatcher(
        exchange="Kraken",
        state_store=JsonFileStateStore(STATE_PATH),
        on_alert=internal_message,
    )
    print("Watching %d token repositories for %s" % (len(watcher.tokens), watcher.exchange))
    result = watcher.poll()
    if result.baseline:
        print("Baseline recorded at %s; run again later to detect changes." % result.checked_at)
    for note in watcher.alerts_to_user_notifications(result.alerts):
        print(json.dumps(note, indent=2, sort_keys=True))
    for err in result.errors:
        print("Transient GitHub error (no alert raised): %s" % json.dumps(err, sort_keys=True))


if __name__ == "__main__":
    main()
```

## Run

```bash
python3 token_code_alerts.py   # first run records a baseline, no alerts
python3 token_code_alerts.py   # later runs print alerts for changes since then
```

Set `GITHUB_TOKEN` for higher GitHub API rate limits (optional). The `on_alert`
callback is where an exchange would forward each alert to its own internal
channels.
