use crate::{
    client::reexports::ReexportSource,
    client::{get_docs::TargetResolution, get_item::Verbosity, list_methods},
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
    #[serde(alias = "path")]
    pub(crate) type_path: String,
    /// Only methods whose name contains this text, case-insensitive.
    #[arg(long)]
    pub(crate) query: Option<String>,
    /// `signature` (default) leaves out the doc summaries; `full` adds them.
    #[serde(default = "default_verbosity")]
    #[arg(long, value_enum, default_value_t = default_verbosity())]
    pub(crate) verbosity: Verbosity,
    /// Maximum number of methods to return. Defaults to 200.
    #[serde(default = "default_limit")]
    #[arg(long, default_value_t = default_limit())]
    pub(crate) limit: usize,
}

/// Summaries are about 40% of a long listing; ask for them when needed.
fn default_verbosity() -> Verbosity {
    Verbosity::Signature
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
        query = args.query.as_deref(),
        verbosity = ?args.verbosity,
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

    if let Some(query) = &args.query {
        let query = query.to_lowercase();
        methods.retain(|method| method.name.to_lowercase().contains(&query));
    }
    let total_methods = methods.len();
    methods.truncate(args.limit);
    if args.verbosity == Verbosity::Signature {
        for method in &mut methods {
            method.summary = None;
        }
    }
    render_response(ListMethodsResult {
        target: docs.target_resolution(),
        methods,
        total_methods,
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_is_an_alias_of_type_path() {
        let args: ListMethodsArgs = serde_json::from_value(serde_json::json!({
            "crate": "axum", "version": "0.8.9", "path": "axum::Router",
        }))
        .unwrap();
        assert_eq!(args.type_path, "axum::Router");
        assert_eq!(args.verbosity, Verbosity::Signature);
    }
}
