use crate::{
    client::inspect_feature_flags,
    context::Context,
    tools::{ReleaseArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct InspectFeatureFlagsArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) release: ReleaseArgs,
}

#[derive(Debug, Serialize)]
struct InspectFeatureFlagsResult {
    features: Vec<inspect_feature_flags::Feature>,
}

#[tracing::instrument(
    name = "tool.inspect_feature_flags",
    skip(context),
    fields(krate = %args.release.krate, version = %args.release.version.as_ref()),
)]
pub(crate) async fn handle(
    context: &Context,
    args: InspectFeatureFlagsArgs,
) -> Result<CallToolResult, McpError> {
    let features = inspect_feature_flags::inspect_feature_flags(
        context,
        &args.release.krate,
        args.release.version.as_ref(),
    )
    .await?;

    render_response(InspectFeatureFlagsResult { features })
}
