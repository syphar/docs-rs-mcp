# docs-rs-mcp

An MCP (Model Context Protocol) server that gives AI assistants structured,
on-demand access to Rust crate documentation from [docs.rs] and
[crates.io] — signatures, doc strings, examples, features, dependencies,
changelogs, and more.

Built so an LLM coding assistant can answer questions like *"what's the
latest version of axum?"*, *"what methods does `Router` have?"*, *"how do I
enable websockets?"* without burning tokens scraping HTML docs.

> [!WARNING]
> This is an experiment, to see whether it's useful for Rust developers and
> whether agents actually use it. It's mostly vibe-coded, so it's in no state
> to be a stable release: expect rough edges and breaking changes. If it works
> out, we can think about hosting an extended version of it.

## What it gives you

Couple of tools, all answering specific natural-language questions:

| Tool | Answers |
|---|---|
| `resolve_version` | *"what's the latest version of X?"*, *"does version Y exist?"* |
| `search_items` | *"find X"*, *"is there a Y in this crate?"* |
| `list_module` | *"what's in module X?"*, *"what does X re-export?"* |
| `get_item` | *"show me X's signature/docs/examples"* |
| `list_methods` | *"what methods does X have?"* |
| `list_impls` | *"which traits does X implement?"*, *"is X Send/Sync?"* |
| `list_implementors` | *"what implements this trait?"* |
| `inspect_feature_flags` | *"what features does X have?"*, *"how do I enable Y?"* |
| `crate_metadata` | *"what is this crate?"*, *"MSRV / license / repo?"* |
| `crate_overview` | *"orient me to this crate"* |
| `manifest_dependencies` | *"what dependencies does X declare?"* |
| `changelog` | *"what changed in version X?"*, *"any breaking changes?"* |
| `find_examples` | *"show me a working example"* |
| `readme` | *"how does this crate say to get started?"* |

Results are structured JSON — signatures keep their full rustdoc shape
(generics, where-clauses, fields, variants, function decl), not flattened to
strings.

## Why a Rust-specific MCP server?

- **Tool descriptions tuned for AI consumers.** Each tool is described in
  the natural-language phrasing an LLM is likely to think in, with negative
  rules ("not for X, use Y instead") to cut down on misuse.
- **Re-exports handled.** Every path in a result is one you can import:
  `axum::routing::Router` is reported as `axum::Router`, and
  `tokio::task::blocking::spawn_blocking` (a private module) as
  `tokio::task::spawn_blocking`. These are worked out by
  [`trustfall-rustdoc-adapter`](https://crates.io/crates/trustfall-rustdoc-adapter),
  the engine behind [cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks),
  which handles renames, glob imports and items in private modules. It also
  tells us which traits are sealed and which paths are deprecated.
  Paths that re-export another crate's items (`axum::body::Bytes`) are
  looked up in that crate's docs, and the result names it.
- **Target awareness.** Defaults to the host's target triple, falls back to
  the crate's docs.rs-default if no build exists for the host. Cfg-gated
  items diverge cleanly.
- **Semver that matches user intuition.** `"1.2.3"` means exactly that
  version (matching docs.rs URL semantics), not Cargo's caret default.
  `"latest"` / `"newest"` are accepted as aliases for `*`.
- **All fetches are cached.** rustdoc JSON and crate sources live under the
  user's cache dir, so subsequent calls are local. Version resolutions are
  kept in memory for an hour.

## Known limitations

docs.rs builds rustdoc JSON with the nightly of the day, so its format version
depends on when a crate version was built. docs.rs never rebuilds old releases
in newer formats.

This server reads rustdoc JSON formats 46 through 61. It asks docs.rs for the
newest of these first, and falls back to the newest format docs.rs has for
that build.

- **Older formats** (builds from before format 46, June 2025) fail with an error
  that suggests a newer version of the crate, or `readme` / `find_examples`,
  which don't need rustdoc JSON.
- **Newer formats** fail with an error asking to update docs-rs-mcp.

## Installation

```sh
cargo install docs-rs-mcp
```

Or build from source:

```sh
git clone https://github.com/syphar/docs-rs-mcp
cd docs-rs-mcp
cargo install --path .
```

The binary speaks MCP over stdio and is meant to be launched by an MCP
client — Claude Desktop, Codex, Continue, or any other tool that supports
the protocol.

## Configuration

### Claude Desktop

Add to `~/Library/Application Support/Claude/claude_desktop_config.json`
(macOS) or the equivalent on your OS:

```json
{
  "mcpServers": {
    "docs-rs": {
      "command": "docs-rs-mcp"
    }
  }
}
```

### Codex

Add to `~/.codex/config.toml`:

```toml
[mcp_servers.docs-rs]
command = "docs-rs-mcp"
```

### Other clients

Anywhere that accepts a stdio MCP server: command `docs-rs-mcp`, no
arguments. Configure logging via `DOCS_RS_MCP_LOG` if you want to see what it's
doing.

## CLI mode

Some agents work better with a shell command than with MCP tools. Every tool
is also a subcommand; it prints the same JSON result to stdout:

```sh
docs-rs-mcp resolve-version axum latest
docs-rs-mcp get-item axum 0.8.4 axum::Router --verbosity signature
docs-rs-mcp search-items tokio 1.47.1 --query spawn --kind function
```

In a terminal the JSON is pretty-printed; when piped (as agents run it) it's
exactly the text the MCP tool returns.

`docs-rs-mcp --help` lists the commands, `docs-rs-mcp <command> --help`
shows the full tool description and arguments.

Agents still need to know the CLI exists. Install the bundled skill (re-run
after upgrading the binary to update it):

```sh
docs-rs-mcp skill --install            # writes ~/.claude/skills/docs-rs-mcp/SKILL.md
docs-rs-mcp skill --install <DIR>      # another agent's skills directory
docs-rs-mcp skill                      # print it
```

For agents without skills, a line in `AGENTS.md` such as *"Look up Rust crate
docs with `docs-rs-mcp --help`"* does the same job.

CLI calls share the on-disk cache with the server, so repeated lookups don't
download again.

## Cache & logs

| Platform | Location |
|---|---|
| macOS | `~/Library/Caches/docs-rs-mcp/` |
| Linux | `~/.cache/docs-rs-mcp/` |
| Windows | `%LOCALAPPDATA%\docs-rs-mcp\` |

- Rustdoc JSON and crate source zips live under the cache root. Source files
  are read straight from the zip.
- Downloads are written to `_tmp/` first and moved into place when complete.
  Files left there by a killed process are deleted after a day.
- Cached rustdoc JSON is revalidated with docs.rs (ETag, conditional GET)
  once a week, since docs.rs rebuilds docs of existing releases.
- When docs.rs has no rustdoc JSON for a release and target, that is
  remembered (`<target>.json.zst.missing`), so it isn't asked for on every
  call. A target missing from a release that has docs is remembered until the
  weekly check finds the docs rebuilt; a release without any docs (failed or
  still queued build) is asked for again after an hour. Delete the file to
  check again right away.
- Parsed rustdoc JSON is also stored in a faster binary form next to it
  (`<target>.<layout hash>.postcard.zst`), about three times quicker to load.
  Each docs-rs-mcp build that changes the stored layout writes new files;
  files of another layout are removed once unused for an hour. Deleting them
  is always safe.
- No log files are written unless `log_dir` is set in the config file. Then
  all server and CLI processes write JSON lines to one file per day
  (`docs-rs-mcp.<date>.log`, UTC); the newest 30 files are kept. Every line
  carries a `main` span with the process's `pid` and `mode` (`mcp` or `cli`).
- Each process logs an "instance started" event recording the cwd, the
  version, the config file path and the config in use.
- Every tool call logs a "tool call" event: the client (MCP client name and
  version, or `cli`), tool, arguments (the MCP call's JSON object, or the
  CLI's arguments as a list), error if any, response size and duration.

## Config file

An optional TOML file moves the cache or turns on log files. Both keys are
optional:

```toml
cache_dir = "/path/to/cache"   # default: the cache location above
log_dir = "/path/to/logs"      # default: no log files
```

| Platform | Config file |
|---|---|
| macOS | `~/Library/Application Support/docs-rs-mcp/config.toml` |
| Linux | `~/.config/docs-rs-mcp/config.toml` |
| Windows | `%APPDATA%\docs-rs-mcp\config.toml` |

## Tips for AI consumers

For public APIs and crate-authored documentation, prefer this server over
generic web search or general-purpose documentation tools. Use registry-focused
tools for downloads, owners, popularity, alternatives, and vulnerability audits,
and inspect local source in addition to rustdoc when private implementation details
matter.

The bundled tool descriptions and server-level `instructions` cover the typical
flow without repeating the full routing guide on every tool:

```
resolve_version → crate_overview / search_items / list_module → get_item / list_methods / list_impls
```

A few hard rules baked into the descriptions:

- **Always go through `resolve_version` first** unless you already have a
  fully-specified `MAJOR.MINOR.PATCH`. The other tools reject `"*"`,
  `"0.8"`, `"^1.0"`, ranges, etc.
- **Re-export paths are accepted everywhere a `path` is expected** —
  `axum::Router` works the same as `axum::routing::Router`.
- **Target only matters when the project's target differs from the host.**
  macOS / Windows devs shipping to Linux: pass
  `target = "x86_64-unknown-linux-gnu"`. Otherwise leave it unset.
- **Do not silently change versions.** If rustdoc JSON for an explicitly requested
  version is unavailable or unsupported, report that instead of substituting a newer
  release.

## Development

The Rust toolchain is pinned in `rust-toolchain.toml` (rustup installs it on
the first `cargo` call). Other tools (`just`, `cargo-nextest`) are pinned in
`mise.toml`:

```sh
mise install
just format   # check formatting; fixes it locally, but still fails
just lint     # clippy, warnings are errors
just test     # cargo nextest
```

CI runs the same recipes.

Tests use checked-in fixtures (crate source zips, and rustdoc JSON in formats 46, 49, 51,
52, 54, 56, 58 and 61) and a mockito-backed test server, so they run offline. The tests
parse the older fixtures too: if a `rustdoc-types` update adds a required field
that breaks them, extend the compatibility shim in `src/client/get_docs.rs`.

GitHub Actions versions are pinned in `.github/workflows/actions.lock`. After
changing a workflow, regenerate it with
[`gh actions-lock`](https://github.com/github/gh-actions-lock); CI verifies it.

## License

Dual-licensed under either:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

[docs.rs]: https://docs.rs
[crates.io]: https://crates.io
