use crate::types::names::{CrateName, Target};
use crate::{
    client::{
        get_docs::{TargetResolution, get_docs},
        get_item::{self, Verbosity},
    },
    context::Context,
    errors::Error,
    tools::render_response,
    types::semver::Version,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

const HOST_TARGET: &str = env!("BUILD_TARGET");

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct GetItemArgs {
    /// Name of the crate on crates.io / docs.rs.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version (e.g. "1.2.3"). Not a semver requirement — call
    /// `resolve_version` first to turn a requirement into a concrete version.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
    /// Fully-qualified path of the item, including the crate name
    /// (e.g. `"axum::Router"` or `"axum::routing::Router"`). Re-export paths
    /// are accepted: `axum::Router` resolves to the canonical
    /// `axum::routing::Router`. The `path` field on the result is always the
    /// canonical one.
    pub(crate) path: String,
    /// How much detail to return. Defaults to `"full"`.
    ///   - `"signature"`: structured signature only (kind, generics,
    ///     fields/variants, function decl, etc.). No `docs`, no `examples`.
    ///   - `"full"`: signature + doc string + extracted Rust code blocks.
    #[serde(default)]
    #[arg(long, value_enum, default_value_t)]
    pub(crate) verbosity: Verbosity,
    /// Target triple. Same semantics as `search_items.target`: defaults to
    /// the host the server was compiled for; falls back to the crate's
    /// docs.rs-default target on 404.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) target: Option<Target>,
}

#[derive(Debug, Serialize)]
struct GetItemResult {
    #[serde(flatten)]
    target: TargetResolution,
    item: get_item::ItemRecord,
}

#[tracing::instrument(
    name = "tool.get_item",
    skip(context),
    fields(
        krate = %args.krate,
        version = %args.version.as_ref(),
        path = %args.path,
        verbosity = ?args.verbosity,
        target = args.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: GetItemArgs,
) -> Result<CallToolResult, McpError> {
    let target = args.target.as_deref().unwrap_or(HOST_TARGET);
    let docs = get_docs(context, &args.krate, args.version.as_ref(), Some(target)).await?;

    let path: Vec<&str> = args.path.split("::").collect();

    let record = get_item::get_item(&docs, &path, args.verbosity)
        .ok_or_else(|| Error::item_not_found(path))?;

    render_response(GetItemResult {
        target: docs.target_resolution(),
        item: record,
    })
}
