use crate::{
    client::{get_docs::TargetResolution, list_implementors},
    context::Context,
    tools::{DocsArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ListImplementorsArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Fully-qualified path of the trait whose implementors to list, including
    /// the crate name (e.g. `"axum::handler::Handler"`). The trait must live
    /// *in this crate* — rustdoc JSON only knows about impls visible in the
    /// crate being queried.
    pub(crate) trait_path: String,
}

#[derive(Debug, Serialize)]
struct ListImplementorsResult {
    #[serde(flatten)]
    target: TargetResolution,
    implementors: Vec<list_implementors::Implementor>,
}

#[tracing::instrument(
    name = "tool.list_implementors",
    skip(context),
    fields(
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        trait_path = %args.trait_path,
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ListImplementorsArgs,
) -> Result<CallToolResult, McpError> {
    let docs = args.docs.load(context).await?;

    let path: Vec<_> = args.trait_path.split("::").collect();

    let implementors = list_implementors::list_implementors(&docs, &path)
        .ok_or_else(|| McpError::resource_not_found("no trait found at the given path", None))?;

    render_response(ListImplementorsResult {
        target: docs.target_resolution(),
        implementors,
    })
}
