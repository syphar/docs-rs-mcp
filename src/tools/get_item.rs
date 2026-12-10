use crate::{
    client::{
        get_docs::TargetResolution,
        get_item::{self, Verbosity},
    },
    context::Context,
    errors::Error,
    tools::{DocsArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct GetItemArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Fully-qualified path of the item, including the crate name
    /// (e.g. `"axum::Router"` or `"axum::routing::Router"`). Re-export paths
    /// are accepted: `axum::Router` resolves to the canonical
    /// `axum::routing::Router`. The `path` field on the result is always the
    /// canonical one.
    pub(crate) path: String,
    /// How much detail to return. Defaults to `"full"`.
    ///   - `"signature"`: structured signature only (kind, generics,
    ///     fields/variants, function decl, etc.). No `docs`, no `examples`.
    ///   - `"full"`: signature + doc string + extracted Rust code blocks.
    #[serde(default)]
    #[arg(long, value_enum, default_value_t)]
    pub(crate) verbosity: Verbosity,
}

#[derive(Debug, Serialize)]
struct GetItemResult {
    #[serde(flatten)]
    target: TargetResolution,
    item: get_item::ItemRecord,
}

#[tracing::instrument(
    name = "tool.get_item",
    skip(context),
    fields(
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        path = %args.path,
        verbosity = ?args.verbosity,
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: GetItemArgs,
) -> Result<CallToolResult, McpError> {
    let docs = args.docs.load(context).await?;

    let path: Vec<&str> = args.path.split("::").collect();

    let record = get_item::get_item(&docs, &path, args.verbosity)
        .ok_or_else(|| Error::item_not_found(path))?;

    render_response(GetItemResult {
        target: docs.target_resolution(),
        item: record,
    })
}
