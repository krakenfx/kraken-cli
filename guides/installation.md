# Installation

One install, no runtime dependencies. It puts three binaries on your PATH:
`kraken`, `kraken-mcp` (the MCP server) and `kraken-shell` (an interactive
shell).

Run `kraken whats-new` for release notes and links to stable GitHub Releases
newer than your installed CLI. The read-only `kraken_whats_new` MCP tool returns
the same report without an API key. If GitHub is unavailable, the report
includes your installed version and marks the latest version unknown.
[Release announcements](https://github.com/krakenfx/kraken-cli/releases)

The CLI checks GitHub Releases in the background on the first launch and again
on the first launch at least seven days after the previous attempt. If GitHub is
unavailable, the command continues and the next automatic check is due in seven
days. If the cache contains a newer release, a later `kraken` or `kraken-shell`
invocation logs one `kraken::release` event on stderr, with `latest`,
`installed` and `details` fields, and `kraken-mcp` writes one
`{"update_notice": ...}` JSON line there instead. `RUST_LOG` cannot silence
either. To opt out, pass `--no-update-check`, set `KRAKEN_NO_UPDATE_CHECK=1`, or
set `update_check = false` under `[settings]` in `config.toml`. After opting
out, `whats-new --skill-cli-version VERSION` checks the active skill locally.
Run `whats-new` without the skill version to request announcements.

## One-liner

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/krakenfx/kraken-cli/releases/latest/download/kraken-cli-installer.sh | sh
```

The installer detects your OS and architecture, downloads the right build, and
installs it. macOS (Apple Silicon and Intel) and Linux (x86_64 and ARM64) are
supported. On Windows, use WSL. AI agents: ask your human before you run the
installer on their machine.

Open a new terminal (or run `source "$HOME/.cargo/env"`), then check that it
works:

```bash
kraken status && kraken ticker BTCUSD
```

<!-- prettier-ignore -->
> [!NOTE]
> `command not found: kraken` right after install? The installer puts the
> binaries in `~/.cargo/bin` (or `$CARGO_HOME/bin` if you set it) and adds that
> folder to your PATH for new terminals only.
>
> - AI agent in the middle of a task: call `~/.cargo/bin/kraken` (or
>   `$CARGO_HOME/bin/kraken`) by its full path for the rest of the session.
> - Terminal: open a new window, or run `source "$HOME/.cargo/env"`
>   (`$CARGO_HOME/env` if you set it, `env.fish` for fish).
> - Claude Code, Codex, or another agent you start in a terminal: quit it, open
>   a new terminal window, and start it there. The old window keeps the old
>   PATH.
> - Cursor, VS Code, Claude Desktop, or another desktop app: quit it and open
>   it again. If it still can't find `kraken`, use the full path that
>   `command -v kraken` prints in a new terminal.

Pre-built binaries are also on the
[GitHub Releases](https://github.com/krakenfx/kraken-cli/releases) page.

## Verifying binaries

Releases are signed with [minisign](https://jedisct1.github.io/minisign/). Every
release archive, its `.sha256` file, the installer script and `SHA256SUMS.txt`
on the [Releases](https://github.com/krakenfx/kraken-cli/releases) page has a
matching `.minisig` signature file.

Download the archive and its `.minisig` into the same folder, then check it
against the public key:

```bash
minisign -Vm kraken-cli-aarch64-apple-darwin.tar.gz -P RWQJue8SwPzZBZO8Up5ppAUqm0wM/gK5yjnam+Dbf7KbY0utkiO+7XCd
```

Public key:

```text
RWQJue8SwPzZBZO8Up5ppAUqm0wM/gK5yjnam+Dbf7KbY0utkiO+7XCd
```

Install minisign with `brew install minisign` (macOS) or `apt install minisign`
(Linux). To check the installer before you run it:

```bash
curl -LO https://github.com/krakenfx/kraken-cli/releases/latest/download/kraken-cli-installer.sh
curl -LO https://github.com/krakenfx/kraken-cli/releases/latest/download/kraken-cli-installer.sh.minisig
minisign -Vm kraken-cli-installer.sh -P RWQJue8SwPzZBZO8Up5ppAUqm0wM/gK5yjnam+Dbf7KbY0utkiO+7XCd && sh kraken-cli-installer.sh
```

<details>
<summary>Build from source</summary>

Requires [Rust](https://rustup.rs/) 1.97 or later. If cargo says a newer rustc
is required, run `rustup update`. A clone pins its toolchain in
`rust-toolchain.toml`, so rustup may download that version on the first build.

A source build is DuckDB-free by default, because the bundled DuckDB C++ build
dominates compile time and only DuckDB tapes need it: writing one
(`kraken record --to duckdb`) or reading one, such as a 0.4.x tape. Pass
`--features record-duckdb` to any command below to include it; the released
binaries already carry it.

Both commands install all three binaries: `kraken`, `kraken-mcp` and
`kraken-shell`.

```bash
cargo install --locked --git https://github.com/krakenfx/kraken-cli kraken-cli
```

Or clone and build:

```bash
git clone https://github.com/krakenfx/kraken-cli.git
cd kraken-cli
cargo install --locked --path crates/kraken-cli
```

If an earlier source install added `kraken-mcp` or `kraken-shell`, cargo stops
with "binary already exists". Run `cargo uninstall kraken-mcp kraken-shell`
first, or add `--force`.

</details>
