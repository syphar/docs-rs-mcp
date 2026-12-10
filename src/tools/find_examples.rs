use crate::{
    client::find_examples,
    context::Context,
    tools::{ReleaseArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct FindExamplesArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) release: ReleaseArgs,
    /// Return only the example with this name (as listed), including its
    /// source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) name: Option<String>,
    /// When `true`, include the source of every example's main file.
    /// Defaults to `false`: names and paths only.
    #[serde(default)]
    #[arg(long)]
    pub(crate) include_content: bool,
}

#[derive(Debug, Serialize)]
struct FindExamplesResult {
    examples: Vec<find_examples::Example>,
}

#[tracing::instrument(
    name = "tool.find_examples",
    skip(context),
    fields(
        krate = %args.release.krate,
        version = %args.release.version.as_ref(),
        name = args.name.as_deref(),
        include_content = args.include_content,
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: FindExamplesArgs,
) -> Result<CallToolResult, McpError> {
    let examples = find_examples::find_examples(
        context,
        &args.release.krate,
        args.release.version.as_ref(),
        args.name.as_deref(),
        args.include_content,
    )
    .await?;

    render_response(FindExamplesResult { examples })
}
