use crate::{
    client::{get_docs::TargetResolution, list_implementors},
    context::Context,
    tools::{DocsArgs, ReexportSource, query_following_reexports, render_response},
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
    #[serde(flatten)]
    implementors: list_implementors::Implementors,
    #[serde(flatten)]
    source: Option<ReexportSource>,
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
    let (docs, implementors, source) =
        query_following_reexports(context, &args.docs, &args.trait_path, |docs, path| {
            list_implementors::list_implementors(docs, path)
        })
        .await?;

    render_response(ListImplementorsResult {
        target: docs.target_resolution(),
        implementors,
        source,
    })
}
