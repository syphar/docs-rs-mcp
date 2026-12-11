use crate::{
    client::{
        get_docs::LoadedDocs,
        items::{Relevance, path_of},
    },
    types::rustdoc_types::ItemKind,
};
use rustdoc_types::{Id, ItemEnum};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Match {
    pub(crate) id: Id,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) kind: ItemKind,
    /// Values declared with `#[doc(alias = "...")]` on the item. These are
    /// also matched by `query` — e.g. searching `"map"` finds `BTreeMap` if
    /// the author aliased it that way. Empty when the item has no aliases.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) aliases: Vec<String>,
    /// `true` when the item is deprecated, or this path to it is.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) deprecated: bool,
    /// Set when this match was reached via a `pub use` re-export rather than
    /// the item's canonical path. Carries info about where the item originally
    /// lives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reexport: Option<Reexport>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Reexport {
    /// Package name of the crate where the original item is defined, as
    /// docs.rs and crates.io know it. `None` if it lives in the same crate as
    /// the rustdoc JSON being searched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_crate: Option<String>,
    /// Version of the source crate, parsed from its `html_root_url` if it
    /// looks like a docs.rs URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_version: Option<String>,
    /// The item's path in the source crate (`tracing_core::field::Visit`),
    /// for looking it up there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_path: Option<String>,
}

impl Reexport {
    /// `source_path` as written in the `pub use`, when there is one.
    pub(crate) fn from_external(
        ext: Option<&rustdoc_types::ExternalCrate>,
        source_path: Option<&str>,
    ) -> Self {
        let (source_crate, source_version) = ext.map(external_source).unzip();
        Self {
            source_crate,
            source_version: source_version.flatten(),
            source_path: source_path.map(|p| p.trim_start_matches("::").to_string()),
        }
    }
}

pub(crate) fn search(
    docs: &LoadedDocs,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) -> Vec<Match> {
    let query_lower = query.map(|q| q.to_lowercase());

    let items = docs
        .index
        .values()
        .flat_map(|item| item_matches(docs, item));

    let mut matches: Vec<Match> = items
        .chain(external_reexports(docs))
        .filter(|m| {
            kind_filter.is_none_or(|kind| kind == m.kind)
                && matches_query(query_lower.as_deref(), m)
        })
        .collect();

    sort_matches(query, &mut matches);
    matches
}

/// Most relevant first; see [`Relevance`].
pub(crate) fn sort_matches(query: Option<&str>, matches: &mut [Match]) {
    matches.sort_by(|left, right| {
        Relevance::of(query, &left.name, &left.path)
            .cmp(&Relevance::of(query, &right.name, &right.path))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.id.cmp(&right.id))
    });
}

/// One match per path the item can be imported by, or its `Type::member`
/// path. Paths other than rustdoc's canonical one are marked as re-exports.
/// Items that can't be named from outside the crate aren't listed.
fn item_matches(docs: &LoadedDocs, item: &rustdoc_types::Item) -> Vec<Match> {
    // Re-exports show up as paths of the item they point at.
    if matches!(item.inner, ItemEnum::Use(_)) {
        return Vec::new();
    }
    let new = |name: String, path: String, reexport: bool| Match {
        id: item.id,
        name,
        deprecated: item.deprecation.is_some() || docs.importable.is_deprecated(&path),
        path,
        kind: item.inner.item_kind().into(),
        aliases: aliases_of(item),
        reexport: reexport.then(|| reexport_info(docs, item)).flatten(),
    };
    let canonical = path_of(docs, &item.id);

    let importable = docs.importable.of(&item.id);
    if !importable.is_empty() {
        return importable
            .iter()
            .map(|path| {
                let name = path.rsplit("::").next().unwrap_or(path).to_string();
                new(name, path.clone(), canonical.as_ref() != Some(path))
            })
            .collect();
    }

    docs.importable
        .member_path(&item.id)
        .flatten()
        .map(|path| {
            new(
                item.name.clone().unwrap_or_default(),
                path.to_string(),
                false,
            )
        })
        .into_iter()
        .collect()
}

/// Whether the lowercased `query` is in the match's name, path or aliases.
fn matches_query(query: Option<&str>, m: &Match) -> bool {
    let Some(q) = query else { return true };
    let mut haystack = format!("{} {}", m.name, m.path);
    for a in &m.aliases {
        haystack.push(' ');
        haystack.push_str(a);
    }
    haystack.to_lowercase().contains(q)
}

/// Extract `#[doc(alias = "...")]` and `#[doc(alias("a", "b"))]` values from
/// an item's pretty-printed attribute strings. Returns an empty vec when none.
fn aliases_of(item: &rustdoc_types::Item) -> Vec<String> {
    item.attrs
        .iter()
        .filter_map(|a| match a {
            rustdoc_types::Attribute::Other(s) => Some(s),
            _ => None,
        })
        .filter(|s| s.contains("doc(alias"))
        .flat_map(|s| extract_quoted_strings(s))
        .collect()
}

fn extract_quoted_strings(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut acc = String::new();
        let mut escaped = false;
        for ch in chars.by_ref() {
            match (escaped, ch) {
                (true, _) => {
                    acc.push(ch);
                    escaped = false;
                }
                (false, '\\') => escaped = true,
                (false, '"') => break,
                (false, _) => acc.push(ch),
            }
        }
        out.push(acc);
    }
    out
}

/// Non-glob `pub use` of items from other crates. Only their path summary is
/// in this crate's JSON, so the match points at the source crate.
fn external_reexports(docs: &LoadedDocs) -> impl Iterator<Item = Match> {
    docs.index
        .values()
        .filter_map(|item| {
            let ItemEnum::Use(u) = &item.inner else {
                return None;
            };
            let target_id = u.id?;
            if u.is_glob || docs.index.contains_key(&target_id) {
                return None;
            }
            let summary = docs.paths.get(&target_id)?;
            let ext = docs.external_crates.get(&summary.crate_id);
            let prefixes = docs.importable.prefixes_of_parent(&item.id);
            Some(prefixes.iter().map(move |prefix| Match {
                id: target_id,
                name: u.name.clone(),
                path: format!("{prefix}::{}", u.name),
                kind: summary.kind.into(),
                // Cross-crate items only have a path summary, no attrs.
                aliases: Vec::new(),
                deprecated: item.deprecation.is_some(),
                reexport: Some(Reexport::from_external(ext, Some(&u.source))),
            }))
        })
        .flatten()
}

/// Where this crate makes another crate's items visible under `prefix`:
/// `pub use futures_util::future;` (`futures::future::*` is
/// `futures_util::future::*`) or `pub use clap_builder::*;` (`clap::*` is
/// `clap_builder::*`). `source_path` is the path in the other crate.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ExternalSource {
    pub(crate) prefix: String,
    pub(crate) source_path: String,
    pub(crate) source_crate: String,
    pub(crate) source_version: Option<String>,
}

pub(crate) fn external_sources(docs: &LoadedDocs) -> Vec<ExternalSource> {
    let mut out: Vec<ExternalSource> = docs
        .index
        .values()
        .filter_map(|item| {
            let ItemEnum::Use(u) = &item.inner else {
                return None;
            };
            let target = u.id.filter(|id| !docs.index.contains_key(id))?;
            let summary = docs.paths.get(&target)?;
            if !u.is_glob && summary.kind != rustdoc_types::ItemKind::Module {
                return None;
            }
            let (source_crate, source_version) =
                external_source(docs.external_crates.get(&summary.crate_id)?);
            Some(
                docs.importable
                    .prefixes_of_parent(&item.id)
                    .iter()
                    .map(move |prefix| ExternalSource {
                        prefix: if u.is_glob {
                            prefix.clone()
                        } else {
                            format!("{prefix}::{}", u.name)
                        },
                        source_path: u.source.trim_start_matches("::").to_string(),
                        source_crate: source_crate.clone(),
                        source_version: source_version.clone(),
                    }),
            )
        })
        .flatten()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A crate re-exported from (`pub use other::*`, `pub use other::module`)
/// whose docs couldn't be loaded, so search didn't cover it. The caller can
/// search `source_crate` / `source_version` directly.
///
/// Items from `source_crate` are reachable at `<prefix>::<item_name>`.
#[derive(Debug, Serialize)]
pub(crate) struct UnexpandedExternalGlob {
    /// Path of the module the glob sits in (e.g. `"axum::extract"` for
    /// `pub use axum_core::*;` written inside `axum::extract`).
    pub(crate) prefix: String,
    /// Package name of the crate the glob pulls from, as docs.rs and
    /// crates.io know it.
    pub(crate) source_crate: String,
    /// Version of `source_crate`, parsed from its `html_root_url`. `None` for
    /// stdlib, path/git deps, or unusual root URLs — use `resolve_version` then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_version: Option<String>,
}

impl UnexpandedExternalGlob {
    /// `Some` when `item` is a glob re-export from another crate. In-crate
    /// globs are expanded by `search` instead.
    pub(crate) fn of(
        docs: &rustdoc_types::Crate,
        item: &rustdoc_types::Item,
        prefix: &str,
    ) -> Option<Self> {
        let ItemEnum::Use(u) = &item.inner else {
            return None;
        };
        let target_id = u.id?;
        if !u.is_glob || docs.index.contains_key(&target_id) {
            return None;
        }
        let summary = docs.paths.get(&target_id)?;
        let (source_crate, source_version) =
            external_source(docs.external_crates.get(&summary.crate_id)?);
        Some(Self {
            prefix: prefix.to_string(),
            source_crate,
            source_version,
        })
    }
}

/// Where a re-exported item comes from; `None` for items of this crate, where
/// it would say nothing.
pub(crate) fn reexport_info(
    docs: &rustdoc_types::Crate,
    target: &rustdoc_types::Item,
) -> Option<Reexport> {
    (target.crate_id != 0)
        .then(|| Reexport::from_external(docs.external_crates.get(&target.crate_id), None))
}

/// Package name and version of an external crate, for docs.rs lookups. Both
/// come from its `html_root_url` (`https://docs.rs/<package>/<version>/...`).
/// Without one, the name falls back to the crate's Rust identifier, which is
/// wrong for packages with dashes (`rmcp_macros` vs `rmcp-macros`).
/// One crate to search for re-exported items, and where its paths appear in
/// the crate the search started from.
#[derive(Debug, PartialEq)]
pub(crate) struct SourceCrate {
    pub(crate) krate: String,
    pub(crate) version: Option<String>,
    /// `(path in this crate, path in the searched crate)`: `futures_util::future`
    /// is `futures::future`.
    pub(crate) mappings: Vec<(String, String)>,
}

/// Group `sources` by crate, so each is searched once. `map` turns a prefix
/// into the paths it has in the searched crate; unmapped sources are dropped.
pub(crate) fn source_crates(
    sources: Vec<ExternalSource>,
    map: impl Fn(&str) -> Vec<String>,
) -> Vec<SourceCrate> {
    let mut out: Vec<SourceCrate> = Vec::new();
    for source in sources {
        let mappings = map(&source.prefix)
            .into_iter()
            .map(|prefix| (source.source_path.clone(), prefix));
        match out
            .iter_mut()
            .find(|c| c.krate == source.source_crate && c.version == source.source_version)
        {
            Some(existing) => existing.mappings.extend(mappings),
            None => out.push(SourceCrate {
                krate: source.source_crate,
                version: source.source_version,
                mappings: mappings.collect(),
            }),
        }
    }
    out.retain(|c| !c.mappings.is_empty());
    out
}

/// `path` of a source crate as paths of the searched crate: one per mapping
/// it lies under (`tracing` is `bevy::log::tracing` and `bevy::utils::tracing`).
pub(crate) fn map_paths(path: &str, mappings: &[(String, String)]) -> Vec<String> {
    mappings
        .iter()
        .filter_map(|(under, prefix)| {
            if path == under {
                return Some(prefix.clone());
            }
            let rest = path.strip_prefix(under.as_str())?.strip_prefix("::")?;
            Some(format!("{prefix}::{rest}"))
        })
        .collect()
}

pub(crate) fn external_source(ext: &rustdoc_types::ExternalCrate) -> (String, Option<String>) {
    let parsed = ext.html_root_url.as_deref().and_then(|url| {
        let mut parts = url.strip_prefix("https://docs.rs/")?.split('/');
        let name = parts.next().filter(|name| !name.is_empty())?;
        let version = parts.next().filter(|version| !version.is_empty())?;
        Some((name.to_string(), version.to_string()))
    });
    match parsed {
        Some((name, version)) => (name, Some(version)),
        None => (ext.name.clone(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::docs_fixture;
    use anyhow::Result;
    use pretty_assertions::assert_eq;

    /// Paths of this crate's items that search returns but `get_item` can't
    /// resolve. Re-exports from other crates are left out: they point there.
    fn unresolvable_search_paths(docs: &LoadedDocs) -> Vec<String> {
        use crate::client::get_item::{Verbosity, get_item};
        search(docs, None, None)
            .into_iter()
            .filter(|m| m.reexport.is_none())
            .filter(|m| {
                let path: Vec<&str> = m.path.split("::").collect();
                get_item(docs, &path, Verbosity::Signature).is_err()
            })
            .map(|m| m.path)
            .collect()
    }

    #[tokio::test]
    #[test_case::test_case("anyhow_1.0.98.json.zst")]
    #[test_case::test_case("ravif_0.12.0.json.zst")]
    #[test_case::test_case("ra-ap-rustc_lexer_0.118.0.json.zst")]
    #[test_case::test_case("oxc_span_0.74.0.json.zst")]
    #[test_case::test_case("rand_0.9.2.json.zst")]
    #[test_case::test_case("anyhow_1.0.100.json.zst")]
    #[test_case::test_case("uuid_1.23.4.json.zst")]
    #[test_case::test_case("axum_0.8.9.json.zst")]
    async fn every_search_path_resolves(fixture: &str) -> Result<()> {
        let docs = docs_fixture(fixture).await?;
        assert_eq!(unresolvable_search_paths(&docs), Vec::<String>::new());
        Ok(())
    }

    /// The same check on real crates from the cache, e.g.
    /// `DOCS_RS_MCP_CHECK="$(find ~/.cache/docs-rs-mcp -name '*.json.zst')"
    /// cargo nextest run search_paths_resolve_in_cache --run-ignored only`.
    #[tokio::test]
    #[ignore]
    async fn search_paths_resolve_in_cache() -> Result<()> {
        use crate::client::get_docs::{LoadedDocs, parse_rustdoc_json};
        let files = std::env::var("DOCS_RS_MCP_CHECK")?;
        let mut failed = Vec::new();
        for file in files.split_whitespace() {
            let Ok(krate) = parse_rustdoc_json(file).await else {
                continue; // unsupported format
            };
            let docs = LoadedDocs::new(krate, None, None, false).await?;
            let bad = unresolvable_search_paths(&docs);
            println!("{file}: {} unresolvable", bad.len());
            if !bad.is_empty() {
                failed.push(format!("{file}: {:?}", &bad[..bad.len().min(5)]));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
        Ok(())
    }

    #[tokio::test]
    async fn test_method_results_rank_exact_first_and_resolve() -> Result<()> {
        use crate::client::get_item::{Verbosity, get_item};

        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let mut matches = search(&docs, Some("route"), None);
        matches.truncate(50);

        assert_eq!(matches[0].name, "route");
        assert!(
            matches.iter().any(|m| m.path == "axum::Router::route"),
            "Router::route has a usable path"
        );
        for m in &matches {
            let path: Vec<&str> = m.path.split("::").collect();
            assert!(
                get_item(&docs, &path, Verbosity::Signature).is_ok(),
                "search result path {} resolves with get_item",
                m.path
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_list_modules() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let results = search(&docs, None, Some(ItemKind::Module));

        assert!(results.iter().all(|m| m.kind == ItemKind::Module));

        assert_eq!(
            results.into_iter().map(|m| m.path).collect::<Vec<_>>(),
            vec![
                "axum",
                "axum::body",
                "axum::error_handling",
                "axum::error_handling::future",
                "axum::extract",
                "axum::extract::connect_info",
                "axum::extract::multipart",
                "axum::extract::path",
                "axum::extract::rejection",
                "axum::extract::ws",
                "axum::extract::ws::close_code",
                "axum::extract::ws::rejection",
                "axum::handler",
                "axum::handler::future",
                "axum::http",
                "axum::middleware",
                "axum::middleware::future",
                "axum::response",
                "axum::response::sse",
                "axum::routing",
                "axum::routing::future",
                "axum::routing::method_routing",
                "axum::serve",
                "axum::test_helpers",
            ]
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_list_modules_filtered() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let results = search(&docs, Some("extract"), Some(ItemKind::Module));

        assert!(results.iter().all(|m| m.kind == ItemKind::Module));

        assert_eq!(
            results.into_iter().map(|m| m.path).collect::<Vec<_>>(),
            vec![
                "axum::extract",
                "axum::extract::connect_info",
                "axum::extract::multipart",
                "axum::extract::path",
                "axum::extract::rejection",
                "axum::extract::ws",
                "axum::extract::ws::close_code",
                "axum::extract::ws::rejection",
            ]
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_list_traits() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let results = search(&docs, None, Some(ItemKind::Trait));

        assert!(results.iter().all(|m| m.kind == ItemKind::Trait));

        assert_eq!(
            results.into_iter().map(|m| m.path).collect::<Vec<_>>(),
            vec![
                "axum::RequestExt",
                "axum::RequestPartsExt",
                "axum::ServiceExt",
                "axum::body::HttpBody",
                "axum::extract::FromRef",
                "axum::extract::FromRequest",
                "axum::extract::FromRequestParts",
                "axum::extract::OptionalFromRequest",
                "axum::extract::OptionalFromRequestParts",
                "axum::extract::connect_info::Connected",
                "axum::extract::ws::OnFailedUpgrade",
                "axum::handler::Handler",
                "axum::handler::HandlerWithoutStateExt",
                "axum::middleware::IntoMapRequestResult",
                "axum::response::IntoResponse",
                "axum::response::IntoResponseParts",
                "axum::serve::Listener",
                "axum::serve::ListenerExt",
            ]
        );

        Ok(())
    }

    #[tokio::test]
    async fn lists_modules_and_globs_from_other_crates() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let sources = external_sources(&docs);

        // `pub use axum_core::extract::rejection::*;`
        let glob = sources
            .iter()
            .find(|s| s.prefix == "axum::extract::rejection")
            .expect("glob");
        assert_eq!(glob.source_path, "axum_core::extract::rejection");
        assert_eq!(glob.source_crate, "axum-core");
        assert_eq!(glob.source_version.as_deref(), Some("0.5.6"));
        // `pub use http;`
        let http = sources
            .iter()
            .find(|s| s.prefix == "axum::http")
            .expect("module");
        assert_eq!(http.source_path, "http");
        Ok(())
    }

    #[test]
    fn paths_map_back_through_nested_reexports() {
        // bevy: `pub use bevy_internal::*;`, which has `pub use bevy_ecs as ecs;`.
        let source = |prefix: &str, source_path: &str, krate: &str| ExternalSource {
            prefix: prefix.to_string(),
            source_path: source_path.to_string(),
            source_crate: krate.to_string(),
            source_version: Some("1.0.0".to_string()),
        };
        let first = source_crates(
            vec![source("bevy", "bevy_internal", "bevy_internal")],
            |p| vec![p.to_string()],
        );
        assert_eq!(first[0].mappings, [("bevy_internal".into(), "bevy".into())]);

        let second = source_crates(
            vec![
                source("bevy_internal::ecs", "bevy_ecs", "bevy_ecs"),
                source(
                    "bevy_internal::ecs::prelude",
                    "bevy_ecs::prelude",
                    "bevy_ecs",
                ),
                source("elsewhere", "x", "x"),
            ],
            |p| map_paths(p, &first[0].mappings),
        );
        // One search of bevy_ecs covers both of its re-exports.
        assert_eq!(second.len(), 1);
        assert_eq!(
            map_paths("bevy_ecs::prelude::Query", &second[0].mappings),
            ["bevy::ecs::prelude::Query", "bevy::ecs::prelude::Query"]
        );
        assert_eq!(
            map_paths("bevy_ecs::system::Query", &second[0].mappings),
            ["bevy::ecs::system::Query"]
        );
        assert!(map_paths("bevy_ecsx::Query", &second[0].mappings).is_empty());
    }

    #[test]
    fn external_source_uses_the_package_name_from_docs_rs() {
        let ext = |name: &str, url: Option<&str>| rustdoc_types::ExternalCrate {
            name: name.to_string(),
            html_root_url: url.map(str::to_string),
            path: Default::default(),
        };
        assert_eq!(
            external_source(&ext(
                "rmcp_macros",
                Some("https://docs.rs/rmcp-macros/3.12.1/x86_64-unknown-linux-gnu/")
            )),
            ("rmcp-macros".to_string(), Some("3.12.1".to_string()))
        );
        assert_eq!(
            external_source(&ext(
                "serde_json",
                Some("https://docs.rs/serde_json/1.0.154/")
            )),
            ("serde_json".to_string(), Some("1.0.154".to_string()))
        );
        assert_eq!(
            external_source(&ext("core", Some("https://doc.rust-lang.org/nightly/"))),
            ("core".to_string(), None)
        );
        assert_eq!(
            external_source(&ext("local", None)),
            ("local".to_string(), None)
        );
    }
}
