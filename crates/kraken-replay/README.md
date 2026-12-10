# kraken-replay

Recorded sessions, read back: the explain-pnl decomposition, paced playback, and
replay pricing.

## Purpose

Two pure consumers of a recorded session timeline. `explain_pnl` decomposes a
stopped session's P&L into plain-terms components — anchored on the totals
`session stop` wrote, with the identity
`price_movement + fees + spread + slippage + residual = total_pnl` holding
exactly by construction. `replay_events` plays a timeline back into a
caller-owned sink on the recorded gaps divided by a speed factor. `ReplayQuotes`
prices a replay session's paper trades off its source tape, so a replayed run
never touches live prices.

## Architecture

The decomposition and playback are projections over
`kraken_session::SessionTimeline` — no I/O construction, no network, no clap.
`ReplayQuotes` is the one part that touches disk: it reads the source tape and
keeps its cursor in the session directory; it never touches the network.
Playback takes a caller-owned `&mut impl Write` and a **pure** renderer
`Fn(&TimelineEvent) -> Result<String, serde_json::Error>`; locking stdout and
choosing the render format stay at the call site. The `PlaybackClock` anchors
absolute deadlines, so an emission that falls behind flushes back-to-back
instead of re-pacing.

- `explain.rs` / `explain/report.rs` — the decomposition and its serialized
  vocabulary
- `playback.rs` — `PlaybackClock`, `replay_events`, the speed bounds
- `mark.rs` — `MarkTable`: the rolling per-symbol mark a recorded market stream
  folds into, handed out as `Quotes` in one currency (`quotes_in`), so a
  replayed account is valued off the tape and never live prices
- `quotes.rs` — `ReplayQuotes`: a replay session's tape as the spot paper
  engine's `SpotQuotes` port. Its settle is the strict fold (an unusable tape is
  no command's to hide), its fills are stamped at session time, and a cursor in
  the session directory keeps a refold from deciding a frame twice
- `source.rs` — `resolve_source_path`: a replay source ref (`tape:<name>`,
  `session:s<n>`) to its JSONL file, refusing a DuckDB-only tape

## Interface

What crosses upward: `explain_pnl(&SessionTimeline) -> Result<PnlReport>`, the
report vocabulary (`PnlReport`, `Anchor`, `ComponentLine`, `ComponentKind`,
`TradeLine`, `MissedFillSection`, `MissedFill`, `MissedOutcome`, `OriginSlice`,
`WindowSummary`, `SymbolWindow`, `EndMarkSource`, `Coverage`), `PlaybackClock`,
`replay_events`, `MIN_SPEED`/`MAX_SPEED`, `resolve_source_path`, `MarkTable`,
`ReplayQuotes`, and `ReplayError`.

`PnlReport`'s serialized shape is a **public contract** (agents consume it over
MCP); fields are additive-only.

## Errors

`ReplayError` — `NotStopped` (no final summary to anchor on; → envelope
`validation`, hint byte-stable), `NewerJournal` (journal records newer than this
build; → `config`), `NoEpoch` (no account initialization to anchor on; →
`validation`), `Source` (a source ref with no JSONL file; → `validation`),
`Emit` (sink failure; → `io`), `Render` (→ `parse`); and from the tape quotes,
`NoMark` (no mark at this tape position yet; → `validation`, text byte-stable),
`CursorIo` (→ `io`), `DamagedCursor` (→ `parse`), and the transparent
`Recording` and `Paper` bridges over the lower crates' errors. Bridged once in
`kraken-app`'s `src/errors.rs`.

## Testing

The full explain suite including proptests and the `PnlReport` serialization
pin; the mark table's median, latch, and canonicalization pins; playback pacing
under paused tokio (no real sleeps); the BrokenPipe-is-a-clean-end pin; and
`tests/replay_pipeline.rs` driving a fixture session end-to-end through the
public API only.

```text
cargo test -p kraken-replay
```
