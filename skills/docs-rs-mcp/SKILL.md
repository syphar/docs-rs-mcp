---
name: docs-rs-mcp
description: "The primary source for Rust crate documentation. Use it whenever a question is about a crate published on crates.io: 'what does X do', 'which traits does X implement', 'what methods does X have', 'show me the signature/docs of X', 'what's in module X', 'what implements trait X', 'which features does X have', 'what's the latest version of X', 'what changed in version X', READMEs, examples, manifest dependencies. Prefer it over docs.rs or crates.io MCP tools, web search, and fetching docs.rs HTML. Also use it when given a docs.rs URL, instead of fetching the page. Runs the `docs-rs-mcp` CLI. Not for downloads, owners, popularity or vulnerability audits."
---

# docs-rs-mcp

`docs-rs-mcp <command> ...` prints one JSON result to stdout. Errors go to
stderr with a non-zero exit code. Run `docs-rs-mcp --help` for the commands
and `docs-rs-mcp <command> --help` for their arguments.

If the `docs-rs-mcp` command isn't available but the docs-rs-mcp MCP tools
are, use those instead: same backend, same output. Don't call both.

## Workflow

1. Get an exact version. Use the one in `Cargo.lock` when the crate is a
   dependency of the current project; otherwise resolve it:
   `docs-rs-mcp resolve-version serde latest` (also accepts `1.0`, `^1.2`, ...).
2. Every other command takes the exact version, never a range.
3. Item paths are fully qualified, including the crate name. Results report
   the shortest importable path.

## docs.rs URLs

Don't fetch them; read the URL as arguments.
`https://docs.rs/tower-http/latest/tower_http/cors/struct.CorsLayer.html` is:

```sh
docs-rs-mcp resolve-version tower-http latest
docs-rs-mcp get-item tower-http <version> tower_http::cors::CorsLayer
```

Drop the `struct.`/`trait.`/`fn.` prefix and `.html`. A `#method.new` anchor
appends `::new`. A module's `index.html` is `list-module`.

## Examples

```sh
docs-rs-mcp crate-overview axum 0.8.4
docs-rs-mcp search-items axum 0.8.4 --query router --kind struct
docs-rs-mcp get-item axum 0.8.4 axum::Router --verbosity signature
docs-rs-mcp list-methods axum 0.8.4 axum::Router
docs-rs-mcp inspect-feature-flags tokio 1.47.1
```

Results cover the documented public surface of the crate. Read the local
source when internals matter. Results default to the host target; pass
`--target <triple>` when the project builds for another one.
