use crate::types::rustdoc_types::ItemKind;
use rustdoc_types::{Id, ItemEnum, Type};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    iter,
};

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
    docs: &rustdoc_types::Crate,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) -> Vec<Match> {
    let query_lower = query.map(|q| q.to_lowercase());
    let member_paths = member_paths(docs);

    let mut matches: Vec<Match> = docs
        .index
        .values()
        .filter_map(|item| {
            // Re-exports are handled separately below.
            if matches!(item.inner, ItemEnum::Use(_)) {
                return None;
            }

            let kind: ItemKind = item.inner.item_kind().into();
            if kind_filter.is_some_and(|filter| filter != kind) {
                return None;
            }

            let path = match (docs.paths.get(&item.id), member_paths.get(&item.id)) {
                (Some(summary), _) => summary.path.join("::"),
                // Members of impls on unnamed types can't be looked up.
                (None, Some(member_path)) => member_path.clone()?,
                (None, None) => item.name.clone()?,
            };
            let name = item.name.clone().unwrap_or_default();
            let aliases = aliases_of(item);

            if !matches_query(query_lower.as_deref(), &name, &path, &aliases) {
                return None;
            }

            Some(Match {
                id: item.id,
                name,
                path,
                kind,
                aliases,
                reexport: None,
            })
        })
        .collect();

    collect_reexports(docs, query_lower.as_deref(), kind_filter, &mut matches);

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

/// `Parent::name` paths for methods, associated items and enum variants, which
/// rustdoc leaves out of `paths`. `get_item` resolves the same form. Members
/// of impls whose `Self` type has no path (e.g. `&mut T`) map to `None`.
fn member_paths(docs: &rustdoc_types::Crate) -> HashMap<Id, Option<String>> {
    let path_of = |id: &Id| docs.paths.get(id).map(|s| s.path.join("::"));
    let mut out = HashMap::new();
    for item in docs.index.values() {
        let (parent, members) = match &item.inner {
            ItemEnum::Trait(t) => (path_of(&item.id), &t.items),
            ItemEnum::Enum(e) => (path_of(&item.id), &e.variants),
            ItemEnum::Impl(imp) => match &imp.for_ {
                Type::ResolvedPath(p) if imp.blanket_impl.is_none() => (path_of(&p.id), &imp.items),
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

fn matches_query<I, S>(query: Option<&str>, name: &str, path: &str, aliases: I) -> bool
where
    S: AsRef<str>,
    I: IntoIterator<Item = S>,
{
    let Some(q) = query else { return true };
    let mut haystack = format!("{name} {path}");
    for a in aliases {
        haystack.push(' ');
        haystack.push_str(a.as_ref());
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

fn collect_reexports(
    docs: &rustdoc_types::Crate,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
    out: &mut Vec<Match>,
) {
    // Canonical path for every in-crate module, used as the prefix for paths
    // we synthesize for re-exports.
    let module_paths: HashMap<Id, String> = docs
        .index
        .iter()
        .filter(|(_, item)| matches!(item.inner, ItemEnum::Module(_)))
        .filter_map(|(id, _)| docs.paths.get(id).map(|s| (*id, s.path.join("::"))))
        .collect();

    // Parent module for each child Id, so we can find the path a `Use` sits in.
    let mut parent_of: HashMap<Id, Id> = HashMap::new();
    for item in docs.index.values() {
        if let ItemEnum::Module(m) = &item.inner {
            for child in &m.items {
                parent_of.insert(*child, item.id);
            }
        }
    }

    let use_ids: Vec<Id> = docs
        .index
        .iter()
        .filter(|(_, item)| matches!(item.inner, ItemEnum::Use(_)))
        .map(|(id, _)| *id)
        .collect();

    for use_id in use_ids {
        let parent_path = parent_of
            .get(&use_id)
            .and_then(|p| module_paths.get(p))
            .cloned()
            .unwrap_or_default();
        // Per-top-level visited set: cycle protection without preventing a
        // given Use from being emitted under multiple distinct paths.
        let mut visited = HashSet::new();
        expand_use(
            docs,
            use_id,
            &parent_path,
            &mut visited,
            out,
            query,
            kind_filter,
        );
    }
}

fn expand_use(
    docs: &rustdoc_types::Crate,
    use_id: Id,
    prefix: &str,
    visited: &mut HashSet<Id>,
    out: &mut Vec<Match>,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) {
    if !visited.insert(use_id) {
        return;
    }

    let Some(item) = docs.index.get(&use_id) else {
        return;
    };
    let ItemEnum::Use(u) = &item.inner else {
        return;
    };
    let Some(target_id) = u.id else {
        // rustdoc couldn't resolve the re-export at all.
        return;
    };
    let Some(target) = docs.index.get(&target_id) else {
        // Target lives in an external crate.
        if !u.is_glob {
            emit_external_reexport(docs, target_id, &u.name, prefix, out, query, kind_filter);
        }
        // External globs are surfaced separately via `unexpanded_external_globs`;
        // the caller (the AI) can follow up by searching the source crate.
        return;
    };

    if !u.is_glob {
        emit_reexport(docs, target, &u.name, prefix, out, query, kind_filter);
        // Re-export chains: `pub use a::b;` where `b` is itself a `use`.
        if matches!(target.inner, ItemEnum::Use(_)) {
            let new_prefix = join_path(prefix, &u.name);
            expand_use(
                docs,
                target_id,
                &new_prefix,
                visited,
                out,
                query,
                kind_filter,
            );
        }
        return;
    }

    // Glob in-index: target must be a module. Enumerate its children at `prefix`.
    expand_module(docs, target_id, prefix, visited, out, query, kind_filter);
}

fn expand_module(
    docs: &rustdoc_types::Crate,
    module_id: Id,
    prefix: &str,
    visited: &mut HashSet<Id>,
    out: &mut Vec<Match>,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) {
    let Some(item) = docs.index.get(&module_id) else {
        return;
    };
    let ItemEnum::Module(m) = &item.inner else {
        return;
    };
    for child_id in &m.items {
        let Some(child) = docs.index.get(child_id) else {
            continue;
        };
        if matches!(child.inner, ItemEnum::Use(_)) {
            expand_use(docs, *child_id, prefix, visited, out, query, kind_filter);
        } else {
            let Some(name) = child.name.as_deref() else {
                continue;
            };
            emit_reexport(docs, child, name, prefix, out, query, kind_filter);
        }
    }
}

fn emit_reexport(
    docs: &rustdoc_types::Crate,
    target: &rustdoc_types::Item,
    name: &str,
    prefix: &str,
    out: &mut Vec<Match>,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) {
    let Some(resolved) = resolve_through_uses(docs, target) else {
        return;
    };
    let kind: ItemKind = resolved.inner.item_kind().into();
    if kind_filter.is_some_and(|filter| filter != kind) {
        return;
    }
    let path = join_path(prefix, name);
    let aliases = aliases_of(resolved);
    if !matches_query(query, name, &path, &aliases) {
        return;
    }
    out.push(Match {
        id: resolved.id,
        name: name.to_string(),
        path,
        kind,
        aliases,
        reexport: Some(reexport_info(docs, resolved)),
    });
}

fn emit_external_reexport(
    docs: &rustdoc_types::Crate,
    target_id: Id,
    name: &str,
    prefix: &str,
    out: &mut Vec<Match>,
    query: Option<&str>,
    kind_filter: Option<ItemKind>,
) {
    let Some(summary) = docs.paths.get(&target_id) else {
        return;
    };
    let kind: ItemKind = summary.kind.into();
    if kind_filter.is_some_and(|filter| filter != kind) {
        return;
    }
    let path = join_path(prefix, name);
    // Aliases aren't available for cross-crate items — we only have the path
    // summary, not the full Item with its attrs.
    if !matches_query(query, name, &path, iter::empty::<String>()) {
        return;
    }

    let ext = docs.external_crates.get(&summary.crate_id);
    out.push(Match {
        id: target_id,
        name: name.to_string(),
        path,
        kind,
        aliases: Vec::new(),
        reexport: Some(Reexport::from_external(ext)),
    });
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

/// Glob re-exports of external crates that this server doesn't expand
/// in-place. One entry per glob occurrence (a single source crate may
/// appear multiple times under different prefixes).
pub(crate) fn unexpanded_external_globs(
    docs: &rustdoc_types::Crate,
) -> Vec<UnexpandedExternalGlob> {
    let module_paths: HashMap<Id, String> = docs
        .index
        .iter()
        .filter(|(_, item)| matches!(item.inner, ItemEnum::Module(_)))
        .filter_map(|(id, _)| docs.paths.get(id).map(|s| (*id, s.path.join("::"))))
        .collect();

    let mut parent_of: HashMap<Id, Id> = HashMap::new();
    for item in docs.index.values() {
        if let ItemEnum::Module(m) = &item.inner {
            for child in &m.items {
                parent_of.insert(*child, item.id);
            }
        }
    }

    let mut result: Vec<UnexpandedExternalGlob> = docs
        .index
        .iter()
        .filter_map(|(use_id, item)| {
            let ItemEnum::Use(u) = &item.inner else {
                return None;
            };
            if !u.is_glob {
                return None;
            }
            let target_id = u.id?;
            // Only the unresolved (external) ones — in-index globs are expanded
            // by `search` directly.
            if docs.index.contains_key(&target_id) {
                return None;
            }
            let summary = docs.paths.get(&target_id)?;
            let ext = docs.external_crates.get(&summary.crate_id)?;
            let prefix = parent_of
                .get(use_id)
                .and_then(|p| module_paths.get(p))
                .cloned()
                .unwrap_or_default();
            let (source_crate, source_version) = external_source(ext);
            Some(UnexpandedExternalGlob {
                prefix,
                source_crate,
                source_version,
            })
        })
        .collect();
    result.sort_by(|a, b| {
        a.prefix
            .cmp(&b.prefix)
            .then_with(|| a.source_crate.cmp(&b.source_crate))
    });
    result
}

pub(crate) fn resolve_through_uses<'a>(
    docs: &'a rustdoc_types::Crate,
    item: &'a rustdoc_types::Item,
) -> Option<&'a rustdoc_types::Item> {
    let mut current = item;
    for _ in 0..32 {
        match &current.inner {
            ItemEnum::Use(u) => {
                let target_id = u.id?;
                current = docs.index.get(&target_id)?;
            }
            _ => return Some(current),
        }
    }
    None
}

fn join_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}::{name}")
    }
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
                get_item(&docs, &path, Verbosity::Signature).is_some(),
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
                "axum::middleware::map_request::IntoMapRequestResult",
                "axum::middleware::map_request::private::Sealed",
                "axum::response::IntoResponse",
                "axum::response::IntoResponseParts",
                "axum::serve::Listener",
                "axum::serve::ListenerExt",
                "axum::serve::listener::Listener",
                "axum::serve::listener::ListenerExt",
                "axum::service_ext::ServiceExt",
            ]
        );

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
