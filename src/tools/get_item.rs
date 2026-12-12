use crate::{
    client::reexports::ReexportSource,
    client::{
        get_docs::TargetResolution,
        get_item::{self, Verbosity},
    },
    context::Context,
    tools::{DocsArgs, query_following_reexports, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct GetItemArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Fully-qualified path of the item, including the crate name
    /// (e.g. `"axum::Router"` or `"axum::routing::Router"`). Any path the item
    /// can be imported or is defined by works. The `path` field on the result
    /// is the shortest importable one (`axum::Router` for both).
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
    #[serde(flatten)]
    source: Option<ReexportSource>,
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
    let (docs, mut record, source) =
        query_following_reexports(context, &args.docs, &args.path, |docs, path| {
            get_item::get_item(docs, path, args.verbosity)
        })
        .await?;
    // `thiserror::Error` is importable as asked; `thiserror_impl::Error`, its
    // path in the crate it came from, isn't a dependency of the caller.
    if source.is_some() {
        record.path = args.path.clone();
    }

    render_response(GetItemResult {
        target: docs.target_resolution(),
        item: record,
        source,
    })
}
