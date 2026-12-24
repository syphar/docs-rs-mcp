use crate::{
    client::{
        get_docs::{LoadedDocs, get_docs},
        reexports::{self, ReexportSource},
    },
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

/// Runs `query` against the docs of `args`, continuing in the crates `path`
/// is re-exported from: see [`reexports::follow`].
pub(crate) async fn query_following_reexports<T>(
    context: &Context,
    args: &DocsArgs,
    path: &str,
    query: impl Fn(&LoadedDocs, &[&str]) -> Result<T, Error>,
) -> Result<(Arc<LoadedDocs>, T, Option<ReexportSource>), Error> {
    reexports::follow(
        context,
        args.target(),
        args.load(context).await?,
        path,
        query,
    )
    .await
}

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
        get_docs(context, &self.krate, &self.version, Some(self.target())).await
    }

    /// The target to load docs for: the one asked for, or the host's.
    pub(crate) fn target(&self) -> &str {
        self.target.as_deref().unwrap_or(HOST_TARGET)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::{get_docs::build_download_url, get_item},
        test_utils::{fixture, test_env},
    };

    /// Serve these rustdoc JSON fixtures as docs.rs would.
    fn mock_docs(
        env: &mut crate::test_utils::TestEnv,
        crates: &[(&str, &str, &str)],
    ) -> anyhow::Result<Vec<mockito::Mock>> {
        crates
            .iter()
            .map(|(krate, version, file)| {
                let url = build_download_url(
                    krate,
                    version,
                    Some(HOST_TARGET),
                    Some(rustdoc_types::FORMAT_VERSION),
                );
                Ok(env
                    .server
                    .mock("GET", url.as_str())
                    .with_body_from_file(fixture(file)?)
                    .create())
            })
            .collect()
    }

    fn structured(result: CallToolResult) -> serde_json::Value {
        result.structured_content.expect("structured result")
    }

    #[tokio::test]
    async fn follows_reexports_into_the_source_crate() -> anyhow::Result<()> {
        let mut env = test_env().await?;
        let _mocks = mock_docs(
            &mut env,
            &[
                ("axum", "0.8.9", "axum_0.8.9.json.zst"),
                ("bytes", "1.11.1", "bytes_1.11.1.json.zst"),
            ],
        )?;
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
            (
                source.source_crate.as_str(),
                source.source_version.as_str(),
                source.source_path.as_str()
            ),
            ("bytes", "1.11.1", "bytes::Bytes::len")
        );

        // Not in bytes either: the error names the path that was asked.
        let err = query_following_reexports(
            env.context(),
            &args,
            "axum::body::Bytes::nope",
            |docs, path| get_item::get_item(docs, path, get_item::Verbosity::Signature),
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("item not found: axum::body::Bytes::nope"),
            "{err}"
        );

        // A crate name from the JSON that would leave the cache dir.
        assert!(
            crate::client::reexports::load_other(
                env.context(),
                args.target(),
                "....",
                Some("1.0.0")
            )
            .await
            .is_none()
        );
        assert!(!env.context().config().cache_dir.join("../../....").exists());

        // Not found in axum and no re-export: the error stays.
        let err = query_following_reexports(env.context(), &args, "axum::Nope", |docs, path| {
            get_item::get_item(docs, path, get_item::Verbosity::Signature)
        })
        .await
        .unwrap_err();
        assert!(matches!(err, Error::ItemNotFound(_)), "{err:?}");
        Ok(())
    }

    #[tokio::test]
    async fn not_found_behind_a_reexport_suggests_the_real_path() -> anyhow::Result<()> {
        let mut env = test_env().await?;
        let _mocks = mock_docs(
            &mut env,
            &[
                ("axum", "0.8.9", "axum_0.8.9.json.zst"),
                ("axum-core", "0.5.6", "axum-core_0.5.6.json.zst"),
            ],
        )?;
        let args: DocsArgs =
            serde_json::from_value(serde_json::json!({"krate": "axum", "version": "0.8.9"}))?;
        // `axum::extract::rejection` globs axum-core, which has no such item there.
        let err = query_following_reexports(
            env.context(),
            &args,
            "axum::extract::rejection::FromRequest",
            |docs, path| get_item::get_item(docs, path, get_item::Verbosity::Signature),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("did you mean axum::extract::FromRequest"),
            "{err}"
        );
        Ok(())
    }

    /// axum re-exports much of its API from axum-core: `pub use
    /// axum_core::extract::rejection::*;` and traits like `FromRequestParts`.
    #[tokio::test]
    async fn tools_answer_through_reexported_crates() -> anyhow::Result<()> {
        let mut env = test_env().await?;
        let _mocks = mock_docs(
            &mut env,
            &[
                ("axum", "0.8.9", "axum_0.8.9.json.zst"),
                ("axum-core", "0.5.6", "axum-core_0.5.6.json.zst"),
            ],
        )?;
        let args = |extra: serde_json::Value| {
            let mut args = serde_json::json!({"krate": "axum", "version": "0.8.9"});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            args
        };

        // Search finds items behind the glob, under axum's path.
        let found = structured(
            search_items::handle(
                env.context(),
                serde_json::from_value(args(serde_json::json!({"query": "BytesRejection"})))?,
            )
            .await?,
        );
        let first = &found["items"][0];
        assert_eq!(first["path"], "axum::extract::rejection::BytesRejection");
        assert_eq!(first["reexport"]["source_crate"], "axum-core");
        assert_eq!(
            first["reexport"]["source_path"],
            "axum_core::extract::rejection::BytesRejection"
        );

        // get_item keeps the importable path that was asked for.
        let item = structured(
            crate::tools::get_item::handle(
                env.context(),
                serde_json::from_value(args(serde_json::json!({
                    "path": "axum::extract::rejection::BytesRejection",
                    "verbosity": "signature",
                })))?,
            )
            .await?,
        );
        assert_eq!(
            item["item"]["path"],
            "axum::extract::rejection::BytesRejection"
        );
        assert_eq!(item["source_crate"], "axum-core");
        assert!(
            item["item"]["signature"]
                .as_str()
                .is_some_and(|s| s.starts_with("pub enum BytesRejection")),
            "{item}"
        );

        // Implementors come from both crates: axum-core's and axum's own.
        let implementors = structured(
            list_implementors::handle(
                env.context(),
                serde_json::from_value(args(serde_json::json!({
                    "trait_path": "axum::extract::FromRequestParts",
                })))?,
            )
            .await?,
        );
        assert_eq!(implementors["source_crate"], "axum-core");
        let types: Vec<_> = implementors["implementors"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["type_path"].as_str())
            .collect();
        assert!(types.contains(&"axum::extract::Query"), "{types:?}");
        assert!(types.iter().any(|t| t.starts_with("http::")), "{types:?}");
        Ok(())
    }
}
