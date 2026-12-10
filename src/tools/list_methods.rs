use crate::{
    client::{get_docs::TargetResolution, list_methods},
    context::Context,
    tools::{DocsArgs, render_response},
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
    let docs = args.docs.load(context).await?;

    let path: Vec<&str> = args.type_path.split("::").collect();

    let methods = list_methods::list_methods(&docs, &path)
        .ok_or_else(|| McpError::resource_not_found("type not found at the given path", None))?;

    render_response(ListMethodsResult {
        target: docs.target_resolution(),
        methods,
    })
}
