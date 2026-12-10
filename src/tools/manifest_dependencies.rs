use crate::{
    client::manifest_dependencies,
    context::Context,
    tools::{ReleaseArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ManifestDependenciesArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) release: ReleaseArgs,
}

#[derive(Debug, Serialize)]
struct ManifestDependenciesResult {
    dependencies: Vec<manifest_dependencies::Dependency>,
}

#[tracing::instrument(
    name = "tool.manifest_dependencies",
    skip(context),
    fields(krate = %args.release.krate, version = %args.release.version.as_ref()),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ManifestDependenciesArgs,
) -> Result<CallToolResult, McpError> {
    let dependencies = manifest_dependencies::manifest_dependencies(
        context,
        &args.release.krate,
        args.release.version.as_ref(),
    )
    .await?;

    render_response(ManifestDependenciesResult { dependencies })
}
