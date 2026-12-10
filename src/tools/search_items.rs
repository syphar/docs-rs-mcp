use crate::types::names::{CrateName, Target};
use crate::{
    client::{
        get_docs::{TargetResolution, get_docs},
        search_items,
    },
    context::Context,
    tools::render_response,
    types::{rustdoc_types::ItemKind, semver::Version},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

/// The triple this binary was compiled for. In almost every case this is
/// also the user's host machine (a Windows dev runs a Windows-compiled
/// docs-rs-mcp), so it's a reasonable default — they'll see docs that match
/// what they'd `use` on their own machine. If docs.rs doesn't have a build
/// for this host, `get_docs` falls back to the crate's docs.rs-default
/// target automatically.
const HOST_TARGET: &str = env!("BUILD_TARGET");

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct SearchItemsArgs {
    /// Name of the crate on crates.io / docs.rs.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version to load rustdoc JSON for (e.g. "1.2.3"). This is
    /// not a semver requirement — ranges like "^1.2" or "*" are not accepted.
    /// Use the `resolve_version` tool first to turn a requirement into a
    /// concrete version. To find the version currently used in a local
    /// project, run `cargo tree -p <crate>` or `cargo pkgid <crate>` in the
    /// project directory, or read it from `Cargo.lock`.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
    /// Optional search text matched against item names and paths
    /// (case-insensitive substring match). Omit to return all items
    /// (subject to `kind` and `limit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) query: Option<String>,
    /// Optional item kind filter, e.g. "struct", "enum", "trait", "function", "module".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long, value_enum)]
    pub(crate) kind: Option<ItemKind>,
    /// Maximum number of matches to return. Defaults to 20.
    #[serde(default = "default_limit")]
    #[arg(long, default_value_t = default_limit())]
    pub(crate) limit: usize,
    /// Target triple to fetch docs for (e.g. `"x86_64-unknown-linux-gnu"`,
    /// `"aarch64-apple-darwin"`, `"x86_64-pc-windows-msvc"`). Defaults to
    /// the host the server was compiled for — usually the user's machine.
    /// Override when the user's project targets something different from
    /// their host (look at `Cargo.toml [build] target`, `.cargo/config.toml`,
    /// or whatever they've said about deployment). Common case: macOS dev
    /// deploying to Linux — pass `"x86_64-unknown-linux-gnu"`.
    ///
    /// If docs.rs has no build for the requested target, the server
    /// transparently falls back to the *crate's* default target — whichever
    /// target the crate author marked as the default in their docs.rs
    /// metadata, served at `/crate/<krate>/<version>/json.zst` without a
    /// platform segment. For most crates that's `x86_64-unknown-linux-gnu`,
    /// but a Windows-centric crate (e.g. `windows-sys`) might default to a
    /// Windows triple. The fallback assumes the crate's public API is the
    /// same across targets — usually true, but `#[cfg(target_os = ...)]`
    /// items will diverge: `std::os::unix::*` only appears on Unix targets,
    /// `std::os::windows::*` only on Windows, etc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) target: Option<Target>,
}

fn default_limit() -> usize {
    20
}

#[derive(Debug, Serialize)]
struct SearchItemsResult {
    #[serde(flatten)]
    target: TargetResolution,
    items: Vec<search_items::Match>,
    /// Number of matches before `limit` was applied, so callers can tell
    /// whether `items` is complete.
    total_matches: usize,
    /// Glob re-exports (`pub use ...::*`) that pull from external crates
    /// the server didn't expand. To enumerate items reachable through these
    /// globs, call `search_items` again against `source_crate` /
    /// `source_version` (resolve_version first if `source_version` is null).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unexpanded_external_globs: Vec<search_items::UnexpandedExternalGlob>,
}

#[tracing::instrument(
    name = "tool.search_items",
    skip(context),
    fields(
        krate = %args.krate,
        version = %args.version.as_ref(),
        query = args.query.as_deref(),
        kind = ?args.kind,
        limit = args.limit,
        target = args.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: SearchItemsArgs,
) -> Result<CallToolResult, McpError> {
    let target = args.target.as_deref().unwrap_or(HOST_TARGET);
    let docs = get_docs(context, &args.krate, args.version.as_ref(), Some(target)).await?;

    let mut items = search_items::search(&docs, args.query.as_deref(), args.kind);
    let total_matches = items.len();
    items.truncate(args.limit);
    let unexpanded_external_globs = search_items::unexpanded_external_globs(&docs);

    render_response(SearchItemsResult {
        target: docs.target_resolution(),
        items,
        total_matches,
        unexpanded_external_globs,
    })
}
