use crate::{
    client::reexports::ReexportSource,
    client::{get_docs::TargetResolution, list_methods},
    context::Context,
    tools::{DocsArgs, query_following_reexports, render_response},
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
    pub(crate) type_path: String,
    /// Maximum number of methods to return. Defaults to 200.
    #[serde(default = "default_limit")]
    #[arg(long, default_value_t = default_limit())]
    pub(crate) limit: usize,
}

/// Big generated crates have thousands (aws-sdk-ec2's `types`: 460 KB).
fn default_limit() -> usize {
    200
}

#[derive(Debug, Serialize)]
struct ListMethodsResult {
    #[serde(flatten)]
    target: TargetResolution,
    methods: Vec<list_methods::Method>,
    /// Number of methods before `limit` was applied.
    total_methods: usize,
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
        limit = args.limit,
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ListMethodsArgs,
) -> Result<CallToolResult, McpError> {
    let (docs, mut methods, source) =
        query_following_reexports(context, &args.docs, &args.type_path, |docs, path| {
            list_methods::list_methods(docs, path)
        })
        .await?;

    let total_methods = methods.len();
    methods.truncate(args.limit);
    render_response(ListMethodsResult {
        target: docs.target_resolution(),
        methods,
        total_methods,
        source,
    })
}
