use crate::{
    client::crate_metadata,
    context::Context,
    tools::{ReleaseArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct CrateMetadataArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) release: ReleaseArgs,
}

#[tracing::instrument(
    name = "tool.crate_metadata",
    skip(context),
    fields(krate = %args.release.krate, version = %args.release.version.as_ref()),
)]
pub(crate) async fn handle(
    context: &Context,
    args: CrateMetadataArgs,
) -> Result<CallToolResult, McpError> {
    let meta =
        crate_metadata::crate_metadata(context, &args.release.krate, args.release.version.as_ref())
            .await?;

    render_response(meta)
}
