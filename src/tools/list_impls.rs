use crate::{
    client::{get_docs::TargetResolution, list_impls},
    context::Context,
    tools::{DocsArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ListImplsArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Fully-qualified path of the type whose impls to list, including the
    /// crate name (e.g. `"axum::routing::Router"` or `"axum::Router"`).
    /// Re-export paths are resolved to the canonical type.
    pub(crate) type_path: String,
}

#[derive(Debug, Serialize)]
struct ListImplsResult {
    #[serde(flatten)]
    target: TargetResolution,
    impls: Vec<list_impls::Impl>,
}

#[tracing::instrument(
    name = "tool.list_impls",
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
    args: ListImplsArgs,
) -> Result<CallToolResult, McpError> {
    let docs = args.docs.load(context).await?;

    let path: Vec<_> = args.type_path.split("::").collect();

    let impls = list_impls::list_impls(&docs, &path).ok_or_else(|| {
        McpError::resource_not_found(
            "no type (struct/enum/union/primitive) found at the given path",
            None,
        )
    })?;

    render_response(ListImplsResult {
        target: docs.target_resolution(),
        impls,
    })
}
