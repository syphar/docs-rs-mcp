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
    let query = args.query.as_deref();

    let mut items = search_items::search(&docs, query, args.kind);
    // Search what this crate re-exports from other crates there, and map the
    // paths back: `futures_util::future::join_all` is `futures::future::join_all`.
    let mut unexpanded_external_globs = Vec::new();
    for source in search_items::external_sources(&docs) {
        let Some((other, version)) = args
            .docs
            .load_other(
                context,
                &source.source_crate,
                source.source_version.as_deref(),
            )
            .await
        else {
            unexpanded_external_globs.push(search_items::UnexpandedExternalGlob {
                prefix: source.prefix,
                source_crate: source.source_crate,
                source_version: source.source_version,
            });
            continue;
        };
        let under_source = format!("{}::", source.source_path);
        for mut m in search_items::search(&other, query, args.kind) {
            let Some(rest) = m.path.strip_prefix(&under_source) else {
                continue;
            };
            m.path = format!("{}::{rest}", source.prefix);
            m.reexport = Some(search_items::Reexport {
                source_crate: Some(source.source_crate.clone()),
                source_version: Some(version.to_string()),
            });
            items.push(m);
        }
    }
    search_items::sort_matches(query, &mut items);
    items.dedup_by(|a, b| a.path == b.path && a.kind == b.kind);
    let total_matches = items.len();
    items.truncate(args.limit);

    render_response(SearchItemsResult {
        target: docs.target_resolution(),
        items,
        total_matches,
        unexpanded_external_globs,
    })
}
