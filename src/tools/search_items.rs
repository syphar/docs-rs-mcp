use crate::{
    client::{get_docs::TargetResolution, search_items},
    context::Context,
    tools::{DocsArgs, render_response},
    types::rustdoc_types::ItemKind,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct SearchItemsArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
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
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        query = args.query.as_deref(),
        kind = ?args.kind,
        limit = args.limit,
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: SearchItemsArgs,
) -> Result<CallToolResult, McpError> {
    let docs = args.docs.load(context).await?;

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
