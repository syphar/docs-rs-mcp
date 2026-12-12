# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with
code in this repository.

docs-rs-mcp is an MCP server (stdio) and CLI that answers questions about Rust
crates from docs.rs rustdoc JSON and crates.io source archives.

## Commands

Toolchain is pinned in `rust-toolchain.toml`; `just`, `cargo-nextest` and
`hyperfine` in `mise.toml` (`mise install`). CI runs the same recipes:

```sh
just format   # cargo fmt check; fixes locally but still fails
just lint     # cargo clippy --all-targets --all-features -- -D warnings
just test     # cargo nextest run --all-features --no-fail-fast
cargo nextest run <filter>        # single test, e.g. `resolve_version`
cargo run -- get-item axum 0.8.9 axum::Router --verbosity signature   # try a tool via the CLI
just bench    # hyperfine on warm CLI calls, tokio up to aws-sdk-ec2
```

Tests run offline: `test_utils::test_env()` gives a `Context` whose docs.rs and
static.crates.io base URLs point at a mockito server; `docs_fixture()` loads
rustdoc JSON from `tests/fixtures/` (formats 46, 49, 51, 52, 54, 56, 58, 61, plus source zips).
`tests/real_world.rs` is the exception: real CLI calls (`run_command`) against
docs.rs on pinned versions, each case with a fresh temp cache dir (about 100
crates downloaded per run). Add a case there for every bug found on a real
crate. Set `DOCS_RS_MCP_LOG` (an `EnvFilter`, not `RUST_LOG`) for logs on stderr.

## Architecture

- **Library plus a thin binary.** `main.rs` only sets mimalloc and calls
  `docs_rs_mcp::main` (`app.rs`: config, tracing, CLI or MCP server). The
  library's public API is just that, `run_command`, `Context` and `Config`;
  everything else stays crate-private.
- **Two front-ends, one set of handlers.** `server.rs` (rmcp `#[tool_router]`)
  and `cli.rs` (clap subcommands) both call
  `tools::<name>::handle(context, args)`. Each `tools/<name>.rs` holds the args
  struct (derives both `clap::Args` and `serde::Deserialize` + `JsonSchema`) and
  a thin handler; shared args are `tools::DocsArgs` (crate, version, target →
  loads rustdoc JSON) and `tools::ReleaseArgs` (crate, version → source zip).
- **`client/`** does the work. Network + cache: `status.rs` (docs.rs
  `status.json` for `resolve_version`), `get_docs.rs` (rustdoc JSON),
  `get_source.rs` (crate source zip). The rest are pure queries over
  `rustdoc_types::Crate`; `get_item::find_item`/`resolve_item` resolve canonical
  _and_ re-export paths and `Type::member` paths, and `items.rs` holds shared
  helpers. `reexports.rs` has everything about items re-exported from other
  crates: finding those `pub use`s, mapping paths between the crates, and
  loading the other crates' docs (`follow` for one path, `search` for all).
- **`client/paths.rs`**: which paths each item can be imported by, built once
  per loaded crate (`LoadedDocs::importable`) with trustfall queries against
  `trustfall-rustdoc-adapter`, the engine behind cargo-semver-checks. It
  handles in-crate re-exports, globs and private modules, plus sealed traits and
  deprecated paths. Our own code adds what its schema lacks: type aliases and
  primitives, members (`Type::method`), and pointers for re-exports from other
  crates (the adapter only sees one crate). Its impl edges include impls that
  only mention a type, so impl and method lookups stay on rustdoc JSON
  (`items::type_impls`). An adapter panic becomes `Error::RustdocIndex`; there
  is no fallback resolver. Return typed `errors::Error`; `From<Error> for ErrorData` maps
  network/IO to internal errors and everything else to not-found.
- **`context.rs`**: config (optional TOML file; `log_dir` unset means no log
  files), the moka caches (resolver: found versions only, 1h; parsed rustdoc
  JSON: weighed by item count), and the base URLs tests override.

### Data sources and caching

- rustdoc JSON: `/crate/<name>/<ver>/<target>/json/<FORMAT_VERSION>.zst`, then
  the newest format (`json.zst`), then the crate's default target
  (`target_fallback`). Default target is the build host (`build.rs` →
  `BUILD_TARGET`). Cached files are revalidated by ETag after a week. A 404
  writes `<target>.json.zst.missing`: it skips the requests for an hour, or
  until any new download for that release when its default target has docs.
- Parsed docs plus the path index are cached next to the JSON as zstd'd
  postcard (`client/docs_cache.rs`), named by a hash of their serde layout
  traced with `serde-reflection`. A new enum in `rustdoc-types` makes
  `docs_cache::tests::layout_is_traceable` fail: add it to `layout()`.
- Formats: `SUPPORTED_FORMAT_VERSIONS` in `get_docs.rs`; older formats are
  upgraded on a `serde_json::Value` in `upgrade_pre_57` before parsing. Some
  docs.rs files are zstd-compressed twice (`open_rustdoc_json` handles it).
  Newer formats are rejected with "Update docs-rs-mcp" (no best-effort parse).
  A format bump needs both `rustdoc-types` and the matching
  `trustfall-rustdoc-adapter` major version; every older format goes through
  the newest adapter after the upgrade (fixtures 46 to 61 test this).
- Sources: `static.crates.io/crates/<name>/<name>-<ver>.zip`, read in place via
  `get_source::Source` (never unpacked). Cache paths use the crates.io index
  layout (`client::dir_for_crate`); downloads go through `cache_dir/_tmp/`.
- Only docs.rs and static.crates.io are contacted (no crates.io API / index).

## Changing or adding a tool

- The tool description _is_ `instructions/tools/<name>.md`
  (`#[doc = include_str!]` in `server.rs`, `long_about` in `cli.rs`). Tests
  require it to match the file, stay ≤150 words and state what it returns;
  server-level text is `instructions/server.md`.
- A new tool needs a `#[tool]` method in `server.rs`, a `Command` variant in
  `cli.rs` (a test checks every tool has a subcommand), and possibly
  `skills/docs-rs-mcp/SKILL.md` (shipped via `docs-rs-mcp skill --install`).
- Crate names and targets are validated by `types::names::{CrateName, Target}`
  since they end up in URLs and cache paths; `types::semver::VersionReq` treats
  a bare `1.2.3` as exact.

## Conventions

- One commit per change; messages are lowercase imperative and explain why.
- Add every user-visible change to `CHANGELOG.md` under `[Unreleased]`, in the
  same commit ([Keep a Changelog](https://keepachangelog.com/en/1.0.0/) sections:
  Added, Changed, Deprecated, Removed, Fixed, Security). On release, rename it to
  `[<version>] - <date>`, add a new empty `[Unreleased]` and update the compare
  links at the bottom.
- In server mode nothing may write to stdout (JSON-RPC over stdio).
