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

    /// Docs of another crate this one re-exports from, for the same target.
    /// `None` when its version is unknown or its docs can't be loaded.
    pub(crate) async fn load_other(
        &self,
        context: &Context,
        krate: &str,
        version: Option<&str>,
    ) -> Option<(Arc<LoadedDocs>, semver::Version)> {
        let version = semver::Version::parse(version?).ok()?;
        let target = self.target.as_deref().unwrap_or(HOST_TARGET);
        let docs = get_docs(context, krate, &version, Some(target))
            .await
            .ok()?;
        Some((docs, version))
    }
}

/// Set on a result that came from another crate's docs: the path asked for
/// was a re-export (`axum::body::Bytes` from `bytes`).
#[derive(Debug, Serialize)]
pub(crate) struct ReexportSource {
    pub(crate) source_crate: String,
    pub(crate) source_version: String,
}

/// Runs `query` against the docs of `args`. When `path` leads into another
/// crate (`pub use bytes::Bytes;`, `pub use clap_builder::*;`), runs it again
/// on that crate's docs with the path translated, for up to three hops.
pub(crate) async fn query_following_reexports<T>(
    context: &Context,
    args: &DocsArgs,
    path: &str,
    query: impl Fn(&LoadedDocs, &[&str]) -> Result<T, Error>,
) -> Result<(Arc<LoadedDocs>, T, Option<ReexportSource>), Error> {
    const MAX_HOPS: usize = 3;
    let mut docs = args.load(context).await?;
    let mut path = path.to_string();
    let mut source = None;
    for hop in 0.. {
        let segments: Vec<&str> = path.split("::").collect();
        let err = match query(&docs, &segments) {
            Ok(found) => return Ok((docs, found, source)),
            Err(err) if hop == MAX_HOPS => return Err(err),
            Err(err) => err,
        };
        // How many segments of `path` the other crate's `source_path` replaces.
        let (replaced, source_path, source_crate, source_version) = match &err {
            Error::ExternalReexport {
                path,
                source_path,
                source_crate,
                source_version,
                ..
            } => (
                path.split("::").count(),
                source_path,
                source_crate,
                source_version,
            ),
            // The glob's module path, without the name looked up in it.
            Error::ExternalGlob {
                path,
                source_path,
                source_crate,
                source_version,
            } => (
                path.split("::").count() - 1,
                source_path,
                source_crate,
                source_version,
            ),
            _ => return Err(err),
        };
        // Missing or unsupported docs: the pointer in `err` says more.
        let Some((next, version)) = args
            .load_other(context, source_crate, source_version.as_deref())
            .await
        else {
            return Err(err);
        };
        let next_path = std::iter::once(source_path.trim_start_matches("::"))
            .chain(segments[replaced..].iter().copied())
            .collect::<Vec<_>>()
            .join("::");
        source = Some(ReexportSource {
            source_crate: source_crate.clone(),
            source_version: version.to_string(),
        });
        docs = next;
        path = next_path;
    }
    unreachable!("the loop returns by MAX_HOPS")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::{get_docs::build_download_url, get_item},
        test_utils::{fixture, test_env},
    };

    #[tokio::test]
    async fn follows_reexports_into_the_source_crate() -> anyhow::Result<()> {
        let mut env = test_env().await?;
        let mut mocks = Vec::new();
        for (krate, version, file) in [
            ("axum", "0.8.9", "axum_0.8.9.json.zst"),
            ("bytes", "1.11.1", "bytes_1.11.1.json.zst"),
        ] {
            let url = build_download_url(
                krate,
                version,
                Some(HOST_TARGET),
                Some(rustdoc_types::FORMAT_VERSION),
            );
            mocks.push(
                env.server
                    .mock("GET", url.as_str())
                    .with_body_from_file(fixture(file)?)
                    .create(),
            );
        }
        let args: DocsArgs =
            serde_json::from_value(serde_json::json!({"krate": "axum", "version": "0.8.9"}))?;

        // `axum::body::Bytes` is `pub use bytes::Bytes;`, `len` a method on it.
        let (docs, item, source) = query_following_reexports(
            env.context(),
            &args,
            "axum::body::Bytes::len",
            |docs, path| get_item::get_item(docs, path, get_item::Verbosity::Signature),
        )
        .await?;
        assert_eq!(item.path, "bytes::Bytes::len");
        assert_eq!(docs.crate_version.as_deref(), Some("1.11.1"));
        let source = source.expect("came from bytes");
        assert_eq!(
            (source.source_crate.as_str(), source.source_version.as_str()),
            ("bytes", "1.11.1")
        );

        // Not found in axum and no re-export: the error stays.
        let err = query_following_reexports(env.context(), &args, "axum::Nope", |docs, path| {
            get_item::get_item(docs, path, get_item::Verbosity::Signature)
        })
        .await
        .unwrap_err();
        assert!(matches!(err, Error::ItemNotFound(_)), "{err:?}");
        Ok(())
    }
}
