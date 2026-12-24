# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `list_methods` takes `query` to keep methods by name.
- `list_methods`, `list_impls` and `list_implementors` accept `path` for the
  type or trait path, as `get_item` and `list_module` name it.

### Changed

- `list_methods` leaves out the doc summaries unless `verbosity` is `full`:
  they were about 40% of a long listing, and big types overflowed the client's
  output limit.
- A path that isn't found names items of the same name under other paths
  (`crate::page::Keyboard` for `crate::Keyboard`), or points to `search_items`.
- The server instructions and the skill tell agents to read a docs.rs URL as
  tool arguments instead of fetching the page.

### Fixed

- `resolve_version` makes one request to docs.rs instead of two for `latest`
  and exact versions, about 200 ms faster.
- `crate_overview` lists the crate root's functions, macros, structs and other
  non-module items, so crates without modules no longer look empty.
- Items of another crate's module that is re-exported a second time inside the
  crate are found: `futures::prelude::future::AbortHandle`, through
  `pub use crate::future;`.
- An item that docs.rs's rustdoc JSON lacks although the crate re-exports it
  (`tokio::net::UnixDatagram`) gets an error saying so, not "item not found".
- A path that isn't found behind re-exports from other crates names items of the
  same name, too: `bevy::ecs::component::Component` for
  `bevy::prelude::Component`, which rustdoc's JSON leaves out because the
  prelude's re-exports are `#[doc(hidden)]`.

## [0.1.0-alpha.8] - 2026-12-12

### Added

- **Re-exports from other crates are followed.** Facade crates like bevy, clap, futures, polars and leptos keep little in their own rustdoc JSON; their items live in the crates they re-export from.
  - `get_item`, `list_impls`, `list_methods`, `list_module` and `list_implementors` continue in the source crate and keep the path you asked for. The result names `source_crate`, `source_version` and `source_path`.
  - `search_items` also searches those crates, and theirs in turn (bevy → bevy_internal → bevy_ecs), loading each crate once and in parallel.
  - Modules with several glob re-exports (`polars::prelude`) and globs behind in-crate globs (`leptos::prelude`) are covered.
- **`get_item` shows Rust source for every item kind:** structs, enums, unions, traits, type aliases, constants, statics, modules, macros, proc macros, variants, fields and associated items, not only functions.
- **`get_item` finds struct and variant fields** (`http::request::Parts::headers`) and reports a `cfg` field from `#[doc(cfg(...))]`, such as `feature = "process"`.
- **"Did you mean":** `search_items` with no matches, and `find_examples` with an unknown name, suggest the closest names.
- **`list_module` and `list_methods` take a `limit`** (default 200) and report the total, so big generated crates (aws-sdk-ec2) no longer return hundreds of KB.
- **Clearer errors:**
  - A release without rustdoc JSON says whether its docs build failed or predates docs.rs's JSON.
  - A path missing its crate prefix gets a hint.
  - `list_methods` on a trait points to `get_item`.
- **The usage log** also records whether an answer came from another crate, used another target's docs, was cut off at the limit, or came with suggestions.
- `tests/real_world.rs` runs 50 real CLI calls against docs.rs, each with a fresh cache.
- `just bench` times warm CLI calls with hyperfine.

### Changed

- **Much faster loading.** Parsed docs are cached next to the JSON as zstd-compressed postcard, mimalloc is the allocator, and CLI calls skip freeing memory at exit. Warm CLI calls take 15–40 ms for ordinary crates, about 0.2 s for a bevy search, and about 0.4–1 s for aws-sdk-ec2.
- **Fewer requests to docs.rs:** a missing rustdoc JSON is remembered for an hour, and a target missing from a release that has docs is remembered until the release is rebuilt.
- **Only importable paths are reported**, never rustdoc's canonical path through private modules; among equally good search matches, shorter paths come first.
- **Cleaner signatures:** `$crate::` and `crate::` become the crate's name, empty traits render as `{}`, and rustc-internal and rustdoc-setting attributes are hidden.
- The crate is now a library plus a thin binary.

## [0.1.0-alpha.7] - 2026-12-11

### Added

- **Re-exports are resolved by [`trustfall-rustdoc-adapter`](https://crates.io/crates/trustfall-rustdoc-adapter)**, the engine behind [cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks), instead of our own `pub use` walking. It handles renames, glob imports (including shadowing) and items in private modules.
  - `search_items` only lists paths you can import: `axum::Json`, not `axum::json::Json` through a private module.
  - A path that names two items, like `axum::serve` (function and module), resolves the same way every time: `get_item` returns the function, `list_module` the module.
  - Methods are listed under the shortest importable path of their type (`axum::Json::from_bytes`).
- `get_item` and `list_implementors` report `sealed: true` for traits other crates can't implement.
- `search_items` marks matches `deprecated: true` when the item is deprecated, or a module or re-export on the way to it is.
- **Usage logs.** With `log_dir` set, every MCP and CLI tool call logs one line: client, tool, arguments, error, response size and duration.

### Changed

- All server and CLI processes write to one log file per day (`docs-rs-mcp.<date>.log`); the newest 30 are kept. Each line carries the process ID and mode (`mcp` or `cli`).
- Rustdoc JSON in formats 49, 51, 52 and 58 is now covered by tests with real docs.rs builds.

## [0.1.0-alpha.6] - 2026-12-11

### Added

- **CLI mode.** Every tool is also a subcommand (`docs-rs-mcp get-item axum 0.8.9 axum::Router`), printing the same JSON as the MCP tool; pretty-printed in a terminal. `docs-rs-mcp skill --install` installs an agent skill that uses it.
- **Older rustdoc JSON:** formats 46–53 are now read too (docs.rs builds from June to mid-July 2025), as are files docs.rs compressed twice.
- `find_examples` takes a `name` to return one example with its source, and finds examples that aren't listed in `Cargo.toml`.
- `list_module` accepts re-export paths, like the other path tools.

### Changed

- Crate sources come straight from static.crates.io as zip files and are read in place, instead of downloading and unpacking the `.crate`. The crates.io index is no longer used.
- **No log files by default.** Set `log_dir` in the config file to get them.
- `find_examples` returns paths inside the crate (`examples/demo.rs`) instead of files in the server's cache.
- Cached rustdoc JSON is revalidated with docs.rs once a week, so rebuilt docs are picked up.
- Not-found version lookups are no longer cached, so newly published crates show up right away.
- Path tools report errors consistently: `item not found: <path>` or `<path> is not a trait/type/module`.

### Removed

- The `--cache-dir` / `--log-dir` flags and the `docs-rs-server` / `resolver-cache-ttl` options; `cache_dir` and `log_dir` go in the config file (see README).

### Fixed

- `list_impls` and `get_item` no longer count impls that only mention a type (like `impl From<Message> for Vec<u8>`) as the type's own.
- `inspect_feature_flags` includes implicit features of optional build and target-specific dependencies.
- Doc code examples are found with a Markdown parser, including `~~~` and indented blocks.
- Crate names and target triples are validated; HTTP requests have connect and read timeouts; the in-memory rustdoc cache is bounded.

## [0.1.0-alpha.5] - 2026-12-07

### Added

- Reads rustdoc JSON formats 54 to 61 (`rustdoc-types` 0.61). The server asks docs.rs for the format it was built for first, and explains unsupported formats depending on whether they're too old or too new.
- Function signatures and impl headers are rendered as Rust source in `get_item`, `list_methods`, `list_impls` and `list_implementors`.
- Methods, associated items and enum variants can be found with `search_items` and looked up with `get_item` (`Type::method`).
- `name` and `crate` are accepted as aliases for the `krate` argument.
- `serverInfo` reports docs-rs-mcp's own name and version.

### Changed

- Tool failures are returned as `isError` tool results instead of protocol errors, so agents see the message.
- HTTP and I/O errors include their cause.
- `list_methods` skips blanket impls and shows full trait paths.
- Licensed under MIT OR Apache-2.0.

### Fixed

- Concurrent calls no longer see half-downloaded crate sources or rustdoc JSON.

## [0.1.0-alpha.4] - 2026-06-20

### Added

- `crate_overview` tool: a compact first look at a crate (metadata, default features, direct dependencies, public modules and the README).
- rustdoc-backed tools report `requested_target`, `resolved_target` and `target_fallback`, so agents can tell when docs.rs served a different target than asked for.

### Fixed

- `inspect_feature_flags` lists the implicit features of optional dependencies, and handles crates without a `[features]` table.

## [0.1.0-alpha.3] - 2026-06-20

### Changed

- `dependency_tree` is renamed to `manifest_dependencies`: it lists the dependencies declared in the crate's `Cargo.toml`, not a resolved tree.
- `resolve_version` treats a bare complete version like `1.2.3` as exactly that version, as the README already said, instead of Cargo's `^1.2.3`. Partial versions (`1.2`) and explicit requirements keep Cargo semantics.

### Fixed

- `resolve_version` cached results by version requirement only, so asking for `*` of a second crate could return the first crate's version.

## [0.1.0-alpha.2] - 2026-06-18

### Added

- `readme` tool: a crate release's README.
- A config file, command-line arguments and optional OpenTelemetry tracing.
- A clear error when docs.rs serves a rustdoc JSON format this server can't read.

### Changed

- Logging is controlled with `DOCS_RS_MCP_LOG` instead of `RUST_LOG`, so the MCP client's own `RUST_LOG` doesn't silence it.
- Tool and server descriptions live in Markdown files under `instructions/`, with a test that they load.
- `changelog` parses changelogs with `parse-changelog`.
- rustdoc JSON is parsed once instead of twice.

## [0.1.0-alpha.1] - 2026-06-13

### Added

First release: an MCP server (stdio) that gives coding agents structured access to Rust crate documentation from docs.rs and crates.io.

Twelve tools: `resolve_version`, `search_items`, `list_module`, `get_item`, `list_methods`, `list_impls`, `list_implementors`, `inspect_feature_flags`, `crate_metadata`, `dependency_tree`, `changelog` and `find_examples`.

- Reads docs.rs rustdoc JSON, so results keep rustdoc's structure (generics, where-clauses, fields, variants) instead of scraped HTML.
- Re-export paths resolve to the canonical item (`axum::Router` → `axum::routing::Router`).
- Defaults to the host's target triple, falling back to the crate's docs.rs default target.
- Downloads are cached in the user's cache directory.

[Unreleased]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.8...HEAD
[0.1.0-alpha.8]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.7...0.1.0-alpha.8
[0.1.0-alpha.7]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.6...0.1.0-alpha.7
[0.1.0-alpha.6]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.5...0.1.0-alpha.6
[0.1.0-alpha.5]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.4...0.1.0-alpha.5
[0.1.0-alpha.4]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.3...0.1.0-alpha.4
[0.1.0-alpha.3]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.2...0.1.0-alpha.3
[0.1.0-alpha.2]: https://github.com/syphar/docs-rs-mcp/compare/0.1.0-alpha.1...0.1.0-alpha.2
[0.1.0-alpha.1]: https://github.com/syphar/docs-rs-mcp/releases/tag/0.1.0-alpha.1
