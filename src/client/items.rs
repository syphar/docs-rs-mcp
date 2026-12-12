//! Helpers shared by the rustdoc JSON queries.

use crate::client::get_docs::LoadedDocs;
use rustdoc_types::{ExternalCrate, Id, Impl, ItemEnum, ItemSummary, Type, Use};

/// The names most like `query`, best first: up to five, for "did you mean".
/// Jaro-Winkler suits short identifiers with typos (`Mutx`: `Mutex`).
pub(crate) fn closest<'a>(query: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let query = query.to_lowercase();
    let mut scored: Vec<(f64, &str)> = names
        .into_iter()
        .map(|name| (strsim::jaro_winkler(&query, &name.to_lowercase()), name))
        .filter(|(score, _)| *score >= 0.85)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
    scored.dedup_by(|a, b| a.1 == b.1);
    scored
        .into_iter()
        .take(5)
        .map(|(_, name)| name.to_string())
        .collect()
}

/// A `pub use` of an item, module or glob from another crate. This crate's
/// JSON only has a path summary of what it points at.
pub(crate) struct ExternalUse<'a> {
    pub(crate) import: &'a Use,
    /// The id this crate's JSON gives the re-exported item.
    pub(crate) target: Id,
    pub(crate) summary: &'a ItemSummary,
    pub(crate) krate: Option<&'a ExternalCrate>,
}

impl ExternalUse<'_> {
    /// As written in the `pub use`, which is importable; the canonical path
    /// can go through private modules (`bytes::bytes::Bytes`).
    pub(crate) fn source_path(&self) -> &str {
        self.import.source.trim_start_matches("::")
    }

    /// Package name and version of the other crate, see [`external_source`].
    pub(crate) fn source(&self) -> Option<(String, Option<String>)> {
        self.krate.map(external_source)
    }
}

/// `Some` when `item` re-exports from another crate.
pub(crate) fn external_use<'a>(
    docs: &'a rustdoc_types::Crate,
    item: &'a rustdoc_types::Item,
) -> Option<ExternalUse<'a>> {
    let ItemEnum::Use(import) = &item.inner else {
        return None;
    };
    let target = import.id.filter(|id| !docs.index.contains_key(id))?;
    let summary = docs.paths.get(&target)?;
    Some(ExternalUse {
        import,
        target,
        summary,
        krate: docs.external_crates.get(&summary.crate_id),
    })
}

/// Package name and version of an external crate, for docs.rs lookups. Both
/// come from its `html_root_url` (`https://docs.rs/<package>/<version>/...`).
/// Without one, the name falls back to the crate's Rust identifier, which is
/// wrong for packages with dashes (`rmcp_macros` vs `rmcp-macros`).
pub(crate) fn external_source(ext: &ExternalCrate) -> (String, Option<String>) {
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

/// `path` with its start `from` replaced by `to`: a re-export makes
/// `futures_util::future::join_all` visible as `futures::future::join_all`.
/// `None` when `path` isn't `from` or below it.
pub(crate) fn rebase(path: &str, from: &str, to: &str) -> Option<String> {
    if path == from {
        return Some(to.to_string());
    }
    let rest = path.strip_prefix(from)?.strip_prefix("::")?;
    Some(format!("{to}::{rest}"))
}

/// Follow `pub use` chains to the item they point at. `None` when the chain
/// leaves this crate, or is longer than 32 links (a cycle).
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

/// First paragraph of the item's docs, joined onto one line: rustdoc's
/// summary. `None` without docs.
pub(crate) fn summary_of(item: &rustdoc_types::Item) -> Option<String> {
    let docs = item.docs.as_deref()?.trim();
    if docs.is_empty() {
        return None;
    }
    // Take up to (but not including) the first blank line — rustdoc's idea
    // of an item's "summary".
    let summary: String = docs
        .lines()
        .take_while(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string();
    (!summary.is_empty()).then_some(summary)
}

/// Canonical `krate::module::Item` path of an item in rustdoc's `paths`.
pub(crate) fn path_of(docs: &rustdoc_types::Crate, id: &Id) -> Option<String> {
    docs.paths.get(id).map(|summary| summary.path.join("::"))
}

/// The path to show for an item: the shortest one it can be imported by, or
/// `Type::member` for members. Never rustdoc's canonical path for items of
/// this crate, which can go through private modules
/// (`tokio::task::blocking::spawn_blocking`); items of other crates keep
/// theirs. `None` for items that can't be named from outside the crate.
pub(crate) fn best_path(docs: &LoadedDocs, id: &Id) -> Option<String> {
    if let Some(path) = docs.importable.of(id).first() {
        return Some(path.clone());
    }
    if let Some(member) = docs.importable.member_path(id) {
        return member.map(str::to_string);
    }
    docs.paths
        .get(id)
        .filter(|summary| summary.crate_id != 0)
        .map(|summary| summary.path.join("::"))
}

/// [`best_path`] of a referenced type or trait, or the path as written when
/// rustdoc doesn't know it.
pub(crate) fn full_path(docs: &LoadedDocs, path: &rustdoc_types::Path) -> String {
    best_path(docs, &path.id).unwrap_or_else(|| path.path.clone())
}

/// Impls of a struct, enum, union or primitive: `impl X for Type` and
/// `impl X for &Type`, including blanket impls rustdoc copied onto the type.
/// rustdoc's own list also has impls that only mention a struct, enum or
/// union, like `impl From<Type> for Vec<u8>`; those are skipped. `None` for
/// other items.
pub(crate) fn type_impls<'a>(
    docs: &'a rustdoc_types::Crate,
    item: &'a rustdoc_types::Item,
) -> Option<std::vec::IntoIter<&'a Impl>> {
    let impl_of = |id: &Id| match &docs.index.get(id)?.inner {
        ItemEnum::Impl(imp) => Some(imp),
        _ => None,
    };
    let (ids, is_primitive) = match &item.inner {
        ItemEnum::Struct(s) => (&s.impls, false),
        ItemEnum::Enum(e) => (&e.impls, false),
        ItemEnum::Union(u) => (&u.impls, false),
        // Impls on primitives have `Type::Primitive`/`Slice`/... as `Self`.
        ItemEnum::Primitive(p) => (&p.impls, true),
        // `impl From<X> for Alias`: rustdoc lists these nowhere but the index.
        ItemEnum::TypeAlias(_) => {
            let impls: Vec<_> = docs
                .index
                .values()
                .filter_map(|i| impl_of(&i.id))
                .filter(|imp| is_type(&imp.for_, item.id))
                .collect();
            return Some(impls.into_iter());
        }
        _ => return None,
    };
    let impls: Vec<_> = ids
        .iter()
        .filter_map(impl_of)
        .filter(|imp| is_primitive || is_type(&imp.for_, item.id))
        .collect();
    Some(impls.into_iter())
}

/// Whether `ty` is the type `id`, or a reference to it.
fn is_type(ty: &Type, id: Id) -> bool {
    match ty {
        Type::ResolvedPath(p) => p.id == id,
        Type::BorrowedRef { type_, .. } => is_type(type_, id),
        _ => false,
    }
}

/// How well an item named `name` at `path` matches a search for `query`;
/// lower sorts first. Exact name matches (same case first), then name
/// prefixes, then the rest; within each, shorter paths first, since the
/// item at `tokio::task::spawn_blocking` is likelier wanted than a method
/// at `tokio::runtime::LocalRuntime::spawn_blocking`. Without a query all
/// items are equal, so listings stay grouped by module.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Relevance {
    name_match: u8,
    depth: usize,
}

impl Relevance {
    pub(crate) fn of(query: Option<&str>, name: &str, path: &str) -> Self {
        let Some(query) = query else {
            return Self {
                name_match: 0,
                depth: 0,
            };
        };
        let name_match = match query {
            query if name == query => 0,
            query if name.eq_ignore_ascii_case(query) => 1,
            query if name.to_lowercase().starts_with(&query.to_lowercase()) => 2,
            _ => 3,
        };
        Self {
            name_match,
            depth: path.matches("::").count(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Relevance, closest};

    #[test]
    fn closest_names_first_and_only_close_ones() {
        let names = ["Mutex", "MutexGuard", "RwLock", "mutex", "Mutex"];
        assert_eq!(closest("Mutx", names), ["Mutex", "mutex", "MutexGuard"]);
        assert!(closest("xqzw", names).is_empty());
    }

    #[test]
    fn relevance_prefers_name_match_then_short_paths() {
        let mut paths = [
            ("spawn_blocking_on", "tokio::task::spawn_blocking_on"),
            (
                "spawn_blocking",
                "tokio::runtime::LocalRuntime::spawn_blocking",
            ),
            ("Spawn_Blocking", "x::Spawn_Blocking"),
            ("spawn_blocking", "tokio::task::spawn_blocking"),
            ("blocking", "tokio::blocking"),
        ];
        paths.sort_by_key(|(name, path)| Relevance::of(Some("spawn_blocking"), name, path));
        assert_eq!(
            paths.iter().map(|(_, path)| *path).collect::<Vec<_>>(),
            [
                "tokio::task::spawn_blocking",
                "tokio::runtime::LocalRuntime::spawn_blocking",
                "x::Spawn_Blocking",
                "tokio::task::spawn_blocking_on",
                "tokio::blocking",
            ]
        );
    }
}
