use crate::types::names::{CrateName, Target};
use crate::{
    client::{
        get_docs::{TargetResolution, get_docs},
        list_methods,
    },
    context::Context,
    tools::render_response,
    types::semver::Version,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

const HOST_TARGET: &str = env!("BUILD_TARGET");

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ListMethodsArgs {
    /// Name of the crate on crates.io / docs.rs.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version. Use `resolve_version` first if you only have a
    /// semver requirement.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
    /// Fully-qualified path of the type whose methods to list, including the
    /// crate name (e.g. `"axum::routing::Router"` or `"axum::Router"`).
    /// Re-export paths are resolved to the canonical type.
    pub(crate) type_path: String,
    /// Target triple. Same semantics as `search_items.target`: defaults to
    /// the host the server was compiled for; falls back to the crate's
    /// docs.rs-default target on 404.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) target: Option<Target>,
}

#[derive(Debug, Serialize)]
struct ListMethodsResult {
    #[serde(flatten)]
    target: TargetResolution,
    methods: Vec<list_methods::Method>,
}

#[tracing::instrument(
    name = "tool.list_methods",
    skip(context),
    fields(
        krate = %args.krate,
        version = %args.version.as_ref(),
        type_path = %args.type_path,
        target = args.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ListMethodsArgs,
) -> Result<CallToolResult, McpError> {
    let target = args.target.as_deref().unwrap_or(HOST_TARGET);
    let docs = get_docs(context, &args.krate, args.version.as_ref(), Some(target)).await?;

    let path: Vec<&str> = args.type_path.split("::").collect();

    let methods = list_methods::list_methods(&docs, &path)
        .ok_or_else(|| McpError::resource_not_found("type not found at the given path", None))?;

    render_response(ListMethodsResult {
        target: docs.target_resolution(),
        methods,
    })
}
