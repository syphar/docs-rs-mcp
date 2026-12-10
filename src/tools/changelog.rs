use crate::types::names::CrateName;
use crate::{client::changelog, context::Context, tools::render_response, types::semver::Version};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ChangelogArgs {
    /// Name of the crate on crates.io.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version (which release's archive to fetch). Use
    /// `resolve_version` first if you only have a semver requirement.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
    /// Optional version string to extract a specific section for (best-effort:
    /// matches a markdown heading containing this string). Omit to return the
    /// full changelog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) section_version: Option<String>,
}

#[tracing::instrument(
    name = "tool.changelog",
    skip(context),
    fields(
        krate = %args.krate,
        version = %args.version.as_ref(),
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
            &args.krate,
            args.version.as_ref(),
            args.section_version.as_deref(),
        )
        .await?,
    )
}
