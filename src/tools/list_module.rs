use crate::{
    client::{get_docs::TargetResolution, list_module, search_items::UnexpandedExternalGlob},
    context::Context,
    tools::{DocsArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ListModuleArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Module path to list, fully qualified including the crate name
    /// (e.g. `"axum::extract"`). Omit to list the crate root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
}

#[derive(Debug, Serialize)]
struct ListModuleResult {
    #[serde(flatten)]
    target: TargetResolution,
    entries: Vec<list_module::Entry>,
    /// Glob re-exports at this module level that target external crates.
    /// Follow up by calling `list_module` (or `search_items`) against
    /// `source_crate` + `source_version`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unexpanded_external_globs: Vec<UnexpandedExternalGlob>,
}

#[tracing::instrument(
    name = "tool.list_module",
    skip(context),
    fields(
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        path = args.path.as_deref(),
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ListModuleArgs,
) -> Result<CallToolResult, McpError> {
    let docs = args.docs.load(context).await?;

    let path: Option<Vec<&str>> = args.path.as_deref().map(|p| p.split("::").collect());
    let listing = list_module::list_module(&docs, path.as_deref())?;

    render_response(ListModuleResult {
        target: docs.target_resolution(),
        entries: listing.entries,
        unexpanded_external_globs: listing.unexpanded_external_globs,
    })
}
