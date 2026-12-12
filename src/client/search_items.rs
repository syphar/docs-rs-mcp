use crate::{
    client::{
        get_docs::LoadedDocs,
        items::{Relevance, path_of},
        reexports::{Reexport, external_reexports, reexport_info},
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
    #[test_case::test_case("axum-core_0.5.6.json.zst")]
    #[test_case::test_case("bytes_1.11.1.json.zst")]
    #[test_case::test_case("thiserror-impl_2.0.17.json.zst")]
    async fn every_search_path_resolves(fixture: &str) -> Result<()> {
        let docs = docs_fixture(fixture).await?;
        assert_eq!(unresolvable_search_paths(&docs), Vec::<String>::new());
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
}
