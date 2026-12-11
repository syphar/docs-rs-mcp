use crate::{
    client::{get_docs::LoadedDocs, items::path_of},
    types::rustdoc_types::ItemKind,
};
use rustdoc_types::{Id, ItemEnum, Type};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Serialize)]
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

#[derive(Debug, Serialize)]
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
}

impl Reexport {
    pub(crate) fn from_external(ext: Option<&rustdoc_types::ExternalCrate>) -> Self {
        let (source_crate, source_version) = ext.map(external_source).unzip();
        Self {
            source_crate,
            source_version: source_version.flatten(),
        }
    }
}

pub(crate) fn search(
    docs: &LoadedDocs,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) -> Vec<Match> {
    let query_lower = query.map(|q| q.to_lowercase());
    let member_paths = member_paths(docs);

    let items = docs
        .index
        .values()
        .flat_map(|item| item_matches(docs, &member_paths, item));

    let mut matches: Vec<Match> = items
        .chain(external_reexports(docs))
        .filter(|m| {
            kind_filter.is_none_or(|kind| kind == m.kind)
                && matches_query(query_lower.as_deref(), m)
        })
        .collect();

    // Exact name matches first (same case before other case), then name
    // prefixes, then everything else.
    let rank = |m: &Match| {
        let (Some(query), Some(q)) = (query, query_lower.as_deref()) else {
            return 0;
        };
        let name = m.name.to_lowercase();
        if m.name == query {
            0
        } else if name == q {
            1
        } else if name.starts_with(q) {
            2
        } else {
            3
        }
    };
    matches.sort_by(|left, right| {
        rank(left)
            .cmp(&rank(right))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.id.cmp(&right.id))
    });

    matches
}

/// One match per path the item can be imported by. Paths other than
/// rustdoc's canonical one are marked as re-exports. Items that can't be
/// imported are listed under their canonical or `Parent::member` path.
fn item_matches(
    docs: &LoadedDocs,
    member_paths: &HashMap<Id, Option<String>>,
    item: &rustdoc_types::Item,
) -> Vec<Match> {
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
        reexport: reexport.then(|| reexport_info(docs, item)),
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

    let path = match (canonical, member_paths.get(&item.id)) {
        (Some(canonical), _) => Some(canonical),
        // Members of impls on unnamed types can't be looked up.
        (None, Some(member_path)) => member_path.clone(),
        (None, None) => item.name.clone(),
    };
    path.map(|path| new(item.name.clone().unwrap_or_default(), path, false))
        .into_iter()
        .collect()
}

/// The shortest path `id` can be imported by, or its canonical path.
pub(crate) fn best_path(docs: &LoadedDocs, id: &Id) -> Option<String> {
    docs.importable
        .of(id)
        .first()
        .cloned()
        .or_else(|| path_of(docs, id))
}

/// `Parent::name` paths for methods, associated items and enum variants, which
/// rustdoc leaves out of `paths`. `get_item` resolves the same form. Members
/// of impls whose `Self` type has no path (e.g. `&mut T`) map to `None`.
fn member_paths(docs: &LoadedDocs) -> HashMap<Id, Option<String>> {
    let mut out = HashMap::new();
    for item in docs.index.values() {
        let (parent, members) = match &item.inner {
            ItemEnum::Trait(t) => (best_path(docs, &item.id), &t.items),
            ItemEnum::Enum(e) => (best_path(docs, &item.id), &e.variants),
            ItemEnum::Impl(imp) => match &imp.for_ {
                Type::ResolvedPath(p) if imp.blanket_impl.is_none() => {
                    (best_path(docs, &p.id), &imp.items)
                }
                _ => (None, &imp.items),
            },
            _ => continue,
        };
        for id in members {
            let Some(name) = docs.index.get(id).and_then(|m| m.name.as_deref()) else {
                continue;
            };
            let path = parent.as_ref().map(|parent| format!("{parent}::{name}"));
            let entry = out.entry(*id).or_insert(None);
            if entry.is_none() {
                *entry = path;
            }
        }
    }
    out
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
                reexport: Some(Reexport::from_external(ext)),
            }))
        })
        .flatten()
}

/// A `pub use ...::*` glob in the searched crate that pulls items from an
/// external crate. The server doesn't expand these — the caller (typically
/// an AI) should call `search_items` again against `source_crate` /
/// `source_version` to enumerate what's reachable through the glob.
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

/// Glob re-exports of external crates that this server doesn't expand
/// in-place. One entry per glob occurrence (a single source crate may
/// appear multiple times under different prefixes).
pub(crate) fn unexpanded_external_globs(docs: &LoadedDocs) -> Vec<UnexpandedExternalGlob> {
    let mut result: Vec<UnexpandedExternalGlob> = docs
        .index
        .values()
        .flat_map(|item| {
            docs.importable
                .prefixes_of_parent(&item.id)
                .iter()
                .filter_map(|prefix| UnexpandedExternalGlob::of(docs, item, prefix))
        })
        .collect();
    result.sort_by(|a, b| {
        a.prefix
            .cmp(&b.prefix)
            .then_with(|| a.source_crate.cmp(&b.source_crate))
    });
    result
}

pub(crate) fn reexport_info(docs: &rustdoc_types::Crate, target: &rustdoc_types::Item) -> Reexport {
    if target.crate_id == 0 {
        return Reexport {
            source_crate: None,
            source_version: None,
        };
    }
    Reexport::from_external(docs.external_crates.get(&target.crate_id))
}

/// Package name and version of an external crate, for docs.rs lookups. Both
/// come from its `html_root_url` (`https://docs.rs/<package>/<version>/...`).
/// Without one, the name falls back to the crate's Rust identifier, which is
/// wrong for packages with dashes (`rmcp_macros` vs `rmcp-macros`).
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

    #[tokio::test]
    async fn test_method_results_rank_exact_first_and_resolve() -> Result<()> {
        use crate::client::get_item::{Verbosity, get_item};

        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let mut matches = search(&docs, Some("route"), None);
        matches.truncate(50);

        assert_eq!(matches[0].name, "route");
        assert!(
            matches
                .iter()
                .any(|m| m.path == "axum::routing::Router::route"),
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
                "test_client",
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
                "axum::middleware::map_request::private::Sealed",
                "axum::response::IntoResponse",
                "axum::response::IntoResponseParts",
                "axum::serve::Listener",
                "axum::serve::ListenerExt",
            ]
        );

        Ok(())
    }

    #[tokio::test]
    async fn reports_external_glob_reexports() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let globs = unexpanded_external_globs(&docs);

        assert_eq!(globs.len(), 1);
        assert_eq!(globs[0].prefix, "axum::extract::rejection");
        assert_eq!(globs[0].source_crate, "axum-core");
        assert_eq!(globs[0].source_version.as_deref(), Some("0.5.6"));
        Ok(())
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
