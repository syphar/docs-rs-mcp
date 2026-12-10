use crate::{
    client::get_docs::{LoadedDocs, get_docs},
    context::Context,
    errors::Error,
    types::{
        names::{CrateName, Target},
        semver::Version,
    },
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;
use std::sync::Arc;

pub(crate) mod changelog;
pub(crate) mod crate_metadata;
pub(crate) mod crate_overview;
pub(crate) mod find_examples;
pub(crate) mod get_item;
pub(crate) mod inspect_feature_flags;
pub(crate) mod list_implementors;
pub(crate) mod list_impls;
pub(crate) mod list_methods;
pub(crate) mod list_module;
pub(crate) mod manifest_dependencies;
pub(crate) mod readme;
pub(crate) mod resolve_version;
pub(crate) mod search_items;

pub(crate) fn render_response<T: Serialize>(response: T) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::structured(
        serde_json::to_value(response)
            .map_err(|err| McpError::internal_error(err.to_string(), None))?,
    ))
}

/// The triple this binary was compiled for. Almost always the user's machine
/// too, so its docs match what they'd `use` locally.
const HOST_TARGET: &str = env!("BUILD_TARGET");

/// Arguments of tools that read a crate release's source or manifest.
#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ReleaseArgs {
    /// Name of the crate on crates.io.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version (e.g. "1.2.3"), not a semver requirement. Read it
    /// from the project's `Cargo.lock`, or call `resolve_version` first.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
}

/// Arguments of tools that read a crate release's rustdoc JSON.
#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct DocsArgs {
    /// Name of the crate on crates.io / docs.rs.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Exact crate version (e.g. "1.2.3"), not a semver requirement. Read it
    /// from the project's `Cargo.lock`, or call `resolve_version` first.
    #[arg(value_parser = crate::types::parse_via_serde::<Version>)]
    pub(crate) version: Version,
    /// Target triple to load docs for (e.g. "x86_64-unknown-linux-gnu",
    /// "aarch64-apple-darwin"). Defaults to the host the server was built
    /// for, usually the user's machine; override when the project targets
    /// something else, like a macOS dev deploying to Linux. Without a docs.rs
    /// build for the target, the crate's default docs.rs target is used and
    /// `target_fallback` is set. Items behind `#[cfg(target_os = ...)]` differ
    /// between targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) target: Option<Target>,
}

impl DocsArgs {
    pub(crate) async fn load(&self, context: &Context) -> Result<Arc<LoadedDocs>, Error> {
        let target = self.target.as_deref().unwrap_or(HOST_TARGET);
        get_docs(context, &self.krate, &self.version, Some(target)).await
    }
}
