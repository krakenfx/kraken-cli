# kraken-cli Skills

59 goal-oriented skill packages for AI agents that operate `kraken-cli`.

See the full [Skills Index](INDEX.md) for the complete categorized list.

To check the copy your agent loaded, read `metadata.kraken_cli_version` in
its `SKILL.md`. Pass that value to `kraken whats-new --skill-cli-version
<VERSION>` or as `skill_cli_version` to the MCP tool `kraken_whats_new`.
The report warns when the skill predates the installed CLI. Copies shipped
before this metadata was added have no release stamp to compare.

## Skill Types

- **Core** (7): Setup, shared contract, autonomy levels, MCP integration, rate limits, order types, error recovery
- **Market Data** (4): Price reads, multi-pair screening, alerts, WebSocket streaming
- **Spot Trading** (8): Order execution, stops, fees, paper testing, paper-to-live promotion, playground sessions, lab experiments, risk controls
- **Futures** (5): Trading lifecycle, risk management, liquidation guard, basis trades, funding carry
- **Strategies** (4): DCA, grid trading, rebalancing, TWAP execution
- **Funding & Earn** (3): Deposits/withdrawals, staking, tax exports
- **Portfolio & Account** (2): Balance analysis, subaccount management
- **Recipes** (26): Multi-step workflows combining multiple skills, including playground drivers

## OpenClaw Setup

From the repository root, symlink all skills:

```bash
cd /path/to/kraken-cli
for skill in skills/kraken-* skills/recipe-*; do
  ln -s "$(pwd)/$skill" ~/.openclaw/skills/
done
```

Install specific skills:

```bash
cp -r skills/kraken-spot-execution ~/.openclaw/skills/
cp -r skills/recipe-start-dca-bot ~/.openclaw/skills/
```
