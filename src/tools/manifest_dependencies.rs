use crate::types::names::CrateName;
use crate::{
    client::manifest_dependencies, context::Context, tools::render_response, types::semver::Version,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ManifestDependenciesArgs {
    /// Name of the crate on crates.io.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version. Use `resolve_version` first if you only have a
    /// semver requirement.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
}

#[derive(Debug, Serialize)]
struct ManifestDependenciesResult {
    dependencies: Vec<manifest_dependencies::Dependency>,
}

#[tracing::instrument(
    name = "tool.manifest_dependencies",
    skip(context),
    fields(krate = %args.krate, version = %args.version.as_ref()),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ManifestDependenciesArgs,
) -> Result<CallToolResult, McpError> {
    let dependencies =
        manifest_dependencies::manifest_dependencies(context, &args.krate, args.version.as_ref())
            .await?;

    render_response(ManifestDependenciesResult { dependencies })
}
