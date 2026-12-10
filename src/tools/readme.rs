use crate::{
    client::readme,
    context::Context,
    tools::{ReleaseArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ReadmeArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) release: ReleaseArgs,
}

#[tracing::instrument(
    name = "tool.readme",
    skip(context),
    fields(krate = %args.release.krate, version = %args.release.version.as_ref()),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ReadmeArgs,
) -> Result<CallToolResult, McpError> {
    render_response(
        readme::readme(context, &args.release.krate, args.release.version.as_ref()).await?,
    )
}
