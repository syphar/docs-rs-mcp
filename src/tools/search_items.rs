use crate::{
    client::{
        get_docs::TargetResolution,
        items::closest,
        reexports::{self, UnexpandedExternalGlob},
        search_items,
    },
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
    /// With no matches: the crate's item names closest to `query`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    did_you_mean: Vec<String>,
    /// Crates re-exported from whose docs couldn't be loaded, so their items
    /// aren't in `items`. Call `search_items` against `source_crate` /
    /// `source_version` (resolve_version first if `source_version` is null).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unexpanded_external_globs: Vec<UnexpandedExternalGlob>,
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
    let query = args.query.as_deref();

    let mut items = search_items::search(&docs, query, args.kind);
    let (reexported, unexpanded_external_globs) =
        reexports::search(context, args.docs.target(), &docs, query, args.kind).await;
    items.extend(reexported);
    search_items::sort_matches(query, &mut items);
    items.dedup_by(|a, b| a.path == b.path && a.kind == b.kind);
    let total_matches = items.len();
    items.truncate(args.limit);
    let did_you_mean = match query {
        // The name part of `sync::Mutx`.
        Some(query) if total_matches == 0 => closest(
            query.rsplit("::").next().unwrap_or(query),
            docs.index.values().filter_map(|item| item.name.as_deref()),
        ),
        _ => Vec::new(),
    };

    render_response(SearchItemsResult {
        target: docs.target_resolution(),
        items,
        total_matches,
        did_you_mean,
        unexpanded_external_globs,
    })
}
