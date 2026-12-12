use crate::{
    client::{
        get_docs::{LoadedDocs, get_docs},
        items::rebase,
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
        // From a URL in the rustdoc JSON, which crate authors can set: it
        // becomes a cache path, so it gets the same checks as user input.
        let krate: CrateName = krate.parse().ok()?;
        let version = semver::Version::parse(version?).ok()?;
        let target = self.target.as_deref().unwrap_or(HOST_TARGET);
        let docs = get_docs(context, &krate, &version, Some(target))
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
    /// The path in `source_crate` (`tracing_core::field::Visit`), for
    /// looking it up there.
    pub(crate) source_path: String,
}

/// Runs `query` against the docs of `args`. When `path` leads into another
/// crate (`pub use bytes::Bytes;`, `pub use clap_builder::*;`), runs it again
/// on that crate's docs with the path translated, as often as it leads on.
/// A module with several glob re-exports (`polars::prelude`) gives several
/// crates to try, one after the other.
pub(crate) async fn query_following_reexports<T>(
    context: &Context,
    args: &DocsArgs,
    path: &str,
    query: impl Fn(&LoadedDocs, &[&str]) -> Result<T, Error>,
) -> Result<(Arc<LoadedDocs>, T, Option<ReexportSource>), Error> {
    let asked = path;
    let mut docs = args.load(context).await?;
    let mut path = path.to_string();
    let mut source = None;
    // Where to look next: `(crate, version, path there)`, last first.
    let mut pending: Vec<(String, Option<String>, String)> = Vec::new();
    // Already tried; dependencies have no cycles, but malformed docs could
    // point back.
    let mut visited = Vec::new();
    // The first pointer into other crates, and whether docs of one failed
    // to load: then the pointer says more than "not found".
    let mut pointer = None;
    let mut failed_to_load = false;
    loop {
        let segments: Vec<&str> = path.split("::").collect();
        match query(&docs, &segments) {
            Ok(found) => return Ok((docs, found, source)),
            // Not in that crate: another glob may have it.
            Err(Error::ItemNotFound(_)) if source.is_some() => {}
            // Errors name the path that was asked, not `clap_builder::...`,
            // which the caller doesn't use.
            Err(Error::TraitNotType(_)) => return Err(Error::TraitNotType(asked.to_string())),
            Err(Error::WrongKind { expected, .. }) => {
                return Err(Error::WrongKind {
                    path: asked.to_string(),
                    expected,
                });
            }
            Err(err) => {
                // `(start of path, what it is in the other crate, crate, version)`
                let leads: Vec<(&str, &str, &str, &Option<String>)> = match &err {
                    Error::ExternalReexport {
                        path,
                        source_path,
                        source_crate,
                        source_version,
                        ..
                    } => vec![(path, source_path, source_crate, source_version)],
                    // The glob's module path, without the name looked up in it.
                    Error::ExternalGlob { path, globs } => globs
                        .iter()
                        .map(|glob| {
                            (
                                path.rsplit_once("::").map_or("", |(module, _)| module),
                                glob.source_path.as_str(),
                                glob.source_crate.as_str(),
                                &glob.source_version,
                            )
                        })
                        .collect(),
                    _ => return Err(err),
                };
                let next: Vec<_> = leads
                    .into_iter()
                    .filter_map(|(replaced, source_path, krate, version)| {
                        let next_path = rebase(&path, replaced, source_path)?;
                        Some((krate.to_string(), version.clone(), next_path))
                    })
                    .collect();
                pending.extend(next.into_iter().rev());
                pointer.get_or_insert(err);
            }
        }
        // The next crate whose docs load.
        loop {
            let Some(lead) = pending.pop() else {
                return Err(match pointer {
                    Some(err) if source.is_none() || failed_to_load => err,
                    _ => Error::ItemNotFound(asked.to_string()),
                });
            };
            if visited.contains(&lead) || visited.len() >= MAX_CRATES {
                continue;
            }
            visited.push(lead.clone());
            let (krate, version, next_path) = lead;
            let Some((next, version)) = args.load_other(context, &krate, version.as_deref()).await
            else {
                failed_to_load = true;
                continue;
            };
            source = Some(ReexportSource {
                source_crate: krate,
                source_version: version.to_string(),
                source_path: next_path.clone(),
            });
            docs = next;
            path = next_path;
            break;
        }
    }
}

/// Malformed docs could point in circles with ever longer paths.
const MAX_CRATES: usize = 32;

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
        assert_eq!(err.to_string(), "item not found: axum::body::Bytes::nope");

        // A crate name from the JSON that would leave the cache dir.
        assert!(
            args.load_other(env.context(), "....", Some("1.0.0"))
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
