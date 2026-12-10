use crate::{
    client::changelog,
    context::Context,
    tools::{ReleaseArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ChangelogArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) release: ReleaseArgs,
    /// Version whose changelog section to return, as written in its heading
    /// (e.g. "0.8.8"). Omit to return every release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) section_version: Option<String>,
}

#[tracing::instrument(
    name = "tool.changelog",
    skip(context),
    fields(
        krate = %args.release.krate,
        version = %args.release.version.as_ref(),
        section_version = args.section_version.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ChangelogArgs,
) -> Result<CallToolResult, McpError> {
    render_response(
        changelog::changelog(
            context,
            &args.release.krate,
            args.release.version.as_ref(),
            args.section_version.as_deref(),
        )
        .await?,
    )
}
