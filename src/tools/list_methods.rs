use crate::{
    client::{get_docs::TargetResolution, list_methods},
    context::Context,
    tools::{DocsArgs, ReexportSource, query_following_reexports, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ListMethodsArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Fully-qualified path of the type whose methods to list, including the
    /// crate name (e.g. `"axum::routing::Router"` or `"axum::Router"`).
    /// Re-export paths are resolved to the canonical type.
    pub(crate) type_path: String,
}

#[derive(Debug, Serialize)]
struct ListMethodsResult {
    #[serde(flatten)]
    target: TargetResolution,
    methods: Vec<list_methods::Method>,
    #[serde(flatten)]
    source: Option<ReexportSource>,
}

#[tracing::instrument(
    name = "tool.list_methods",
    skip(context),
    fields(
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        type_path = %args.type_path,
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ListMethodsArgs,
) -> Result<CallToolResult, McpError> {
    let (docs, methods, source) =
        query_following_reexports(context, &args.docs, &args.type_path, |docs, path| {
            list_methods::list_methods(docs, path)
        })
        .await?;

    render_response(ListMethodsResult {
        target: docs.target_resolution(),
        methods,
        source,
    })
}
