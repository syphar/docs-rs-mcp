//! Items a crate re-exports from other crates. rustdoc JSON only describes
//! one crate: for `pub use bytes::Bytes;` or `pub use clap_builder::*;` it
//! has a path summary at most, so lookups continue in the other crate's
//! docs, and its paths are mapped back to the ones the caller asked for.

use crate::{
    client::{
        get_docs::{LoadedDocs, get_docs},
        get_item::{resolve_items, unknown_path},
        search_items::{self, Match},
    },
    context::Context,
    errors::{Error, GlobSource},
    types::{names::CrateName, rustdoc_types::ItemKind},
};
use futures_util::StreamExt as _;
use rustdoc_types::{ExternalCrate, Id, ItemEnum, ItemSummary, Use};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

/// A `pub use` of an item, module or glob from another crate. This crate's
/// JSON only has a path summary of what it points at.
pub(crate) struct ExternalUse<'a> {
    pub(crate) import: &'a Use,
    /// The path in the other crate, see [`source_path`].
    pub(crate) source_path: String,
    /// The id this crate's JSON gives the re-exported item.
    pub(crate) target: Id,
    pub(crate) summary: &'a ItemSummary,
    pub(crate) krate: Option<&'a ExternalCrate>,
}

impl ExternalUse<'_> {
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
        source_path: source_path(docs, import, summary),
        target,
        summary,
        krate: docs.external_crates.get(&summary.crate_id),
    })
}

/// The path of a re-exported item in the other crate: as written in the
/// `pub use`, which is importable. A path through this crate
/// (`pub use crate::future;`, itself from `futures_util`) means nothing there,
/// so that gives the canonical path, which can go through private modules
/// (`bytes::bytes::Bytes`).
fn source_path(docs: &rustdoc_types::Crate, import: &Use, summary: &ItemSummary) -> String {
    let written = import.source.trim_start_matches("::");
    let start = written.split("::").next();
    if docs
        .external_crates
        .values()
        .any(|krate| Some(krate.name.as_str()) == start)
    {
        written.to_string()
    } else {
        summary.path.join("::")
    }
}

/// Package name and version of an external crate, for docs.rs lookups. Both
/// come from its `html_root_url` (`https://docs.rs/<package>/<version>/...`).
/// Without one, the name falls back to the crate's Rust identifier, which is
/// wrong for packages with dashes (`rmcp_macros` vs `rmcp-macros`).
fn external_source(ext: &ExternalCrate) -> (String, Option<String>) {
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
fn rebase(path: &str, from: &str, to: &str) -> Option<String> {
    if path == from {
        return Some(to.to_string());
    }
    let rest = path.strip_prefix(from)?.strip_prefix("::")?;
    Some(format!("{to}::{rest}"))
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

/// Non-glob `pub use` of items from other crates. Only their path summary is
/// in this crate's JSON, so the match points at the source crate.
pub(crate) fn external_reexports(docs: &LoadedDocs) -> impl Iterator<Item = Match> {
    docs.index
        .values()
        .filter_map(|item| {
            let ext = external_use(docs, item).filter(|ext| !ext.import.is_glob)?;
            let prefixes = docs.importable.prefixes_of_parent(&item.id);
            Some(prefixes.iter().map(move |prefix| Match {
                id: ext.target,
                name: ext.import.name.clone(),
                path: format!("{prefix}::{}", ext.import.name),
                kind: ext.summary.kind.into(),
                // Cross-crate items only have a path summary, no attrs.
                aliases: Vec::new(),
                deprecated: item.deprecation.is_some(),
                reexport: Some(Reexport::from_external(ext.krate, Some(&ext.source_path))),
            }))
        })
        .flatten()
}

/// Where this crate makes another crate's items visible under `prefix`:
/// `pub use futures_util::future;` (`futures::future::*` is
/// `futures_util::future::*`) or `pub use clap_builder::*;` (`clap::*` is
/// `clap_builder::*`). `source_path` is the path in the other crate.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ExternalSource {
    pub(crate) prefix: String,
    pub(crate) source_path: String,
    pub(crate) source_crate: String,
    pub(crate) source_version: Option<String>,
}

fn external_sources(docs: &LoadedDocs) -> Vec<ExternalSource> {
    let mut out: Vec<ExternalSource> = docs
        .index
        .values()
        .filter_map(|item| {
            let ext = external_use(docs, item).filter(|ext| {
                ext.import.is_glob || ext.summary.kind == rustdoc_types::ItemKind::Module
            })?;
            let (source_crate, source_version) = ext.source()?;
            Some(
                docs.importable
                    .prefixes_of_parent(&item.id)
                    .iter()
                    .map(move |prefix| ExternalSource {
                        prefix: if ext.import.is_glob {
                            prefix.clone()
                        } else {
                            format!("{prefix}::{}", ext.import.name)
                        },
                        source_path: ext.source_path.clone(),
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
        let (source_crate, source_version) = external_use(docs, item)
            .filter(|ext| ext.import.is_glob)?
            .source()?;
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

/// One crate to search for re-exported items, and where its paths appear in
/// the crate the search started from.
#[derive(Debug, PartialEq)]
struct SourceCrate {
    pub(crate) krate: String,
    pub(crate) version: Option<String>,
    /// `(path in this crate, path in the searched crate)`: `futures_util::future`
    /// is `futures::future`.
    pub(crate) mappings: Vec<(String, String)>,
}

/// Group `sources` by crate, so each is searched once. `map` turns a prefix
/// into the paths it has in the searched crate; unmapped sources are dropped.
fn source_crates(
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
fn map_paths(path: &str, mappings: &[(String, String)]) -> Vec<String> {
    mappings
        .iter()
        .filter_map(|(under, prefix)| rebase(path, under, prefix))
        .collect()
}

/// The `pub use`s from other crates in `module`, also those that an
/// in-crate glob brings in: `leptos::prelude` has `pub use export_types::*;`
/// and that private module has `pub use reactive_graph::signal::*;`.
fn external_uses_in<'a>(
    docs: &'a rustdoc_types::Crate,
    module: &'a rustdoc_types::Module,
) -> Vec<ExternalUse<'a>> {
    let mut out = Vec::new();
    let mut modules = vec![module];
    // Globs can form cycles (`pub use super::*`).
    let mut seen = Vec::new();
    while let Some(module) = modules.pop() {
        for item in module.items.iter().filter_map(|id| docs.index.get(id)) {
            if let Some(ext) = external_use(docs, item) {
                out.push(ext);
            } else if let ItemEnum::Use(u) = &item.inner
                && u.is_glob
                && let Some(target) = u.id.filter(|id| !seen.contains(id))
                && let Some(ItemEnum::Module(inner)) = docs.index.get(&target).map(|i| &i.inner)
            {
                seen.push(target);
                modules.push(inner);
            }
        }
    }
    out
}

pub(crate) fn external_reexport(docs: &LoadedDocs, path: &[&str]) -> Option<Error> {
    let (name, parent) = path.split_last()?;
    let module = resolve_items(docs, parent)
        .into_iter()
        .find_map(|(_, item)| match &item.inner {
            ItemEnum::Module(m) => Some(m),
            _ => None,
        })?;
    let external_uses = || {
        external_uses_in(docs, module)
            .into_iter()
            .filter_map(|ext| {
                let source = ext.source()?;
                Some((ext, source))
            })
    };
    let named = external_uses().find_map(|(ext, (source_crate, source_version))| {
        if ext.import.is_glob || ext.import.name != *name {
            return None;
        }
        let kind = clap::ValueEnum::to_possible_value(&ItemKind::from(ext.summary.kind))
            .map(|v| v.get_name().to_string())
            .unwrap_or_default();
        Some(Error::ExternalReexport {
            path: path.join("::"),
            kind,
            source_path: ext.source_path.clone(),
            source_crate,
            source_version,
        })
    });
    // `clap::Parser` comes from `pub use clap_builder::*`: which names that
    // brings in is only known from the other crate's docs. A prelude can
    // have several (`polars::prelude`), and any of them can have the name.
    named.or_else(|| {
        let globs: Vec<GlobSource> = external_uses()
            .filter(|(ext, _)| ext.import.is_glob)
            .map(|(ext, (source_crate, source_version))| GlobSource {
                source_path: ext.source_path.clone(),
                source_crate,
                source_version,
            })
            .collect();
        (!globs.is_empty()).then(|| Error::ExternalGlob {
            path: path.join("::"),
            globs,
        })
    })
}

/// The other crate's item that `path` re-exports by name
/// (`pub use tower_service::Service;` at `tower::Service`).
pub(crate) fn external_target(docs: &LoadedDocs, path: &[&str]) -> Option<Id> {
    let (name, parent) = path.split_last()?;
    resolve_items(docs, parent)
        .into_iter()
        .find_map(|(_, item)| match &item.inner {
            ItemEnum::Module(m) => external_uses_in(docs, m)
                .into_iter()
                .find(|ext| !ext.import.is_glob && ext.import.name == *name)
                .map(|ext| ext.target),
            _ => None,
        })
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

/// Runs `query` against `docs`. When `path` leads into another
/// crate (`pub use bytes::Bytes;`, `pub use clap_builder::*;`), runs it again
/// on that crate's docs with the path translated, as often as it leads on.
/// A module with several glob re-exports (`polars::prelude`) gives several
/// crates to try, one after the other.
pub(crate) async fn follow<T>(
    context: &Context,
    target: &str,
    mut docs: Arc<LoadedDocs>,
    path: &str,
    query: impl Fn(&LoadedDocs, &[&str]) -> Result<T, Error>,
) -> Result<(Arc<LoadedDocs>, T, Option<ReexportSource>), Error> {
    let asked = path;
    let asked_docs = docs.clone();
    let mut path = path.to_string();
    let mut source = None;
    // Where to look next, last first.
    let mut pending: Vec<Lead> = Vec::new();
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
                let Some(leads) = leads(&err, &path) else {
                    return Err(err);
                };
                pending.extend(leads.into_iter().rev());
                pointer.get_or_insert(err);
            }
        }
        // The next crate whose docs load.
        loop {
            let Some(lead) = pending.pop() else {
                return Err(match pointer {
                    Some(err) if source.is_none() || failed_to_load => err,
                    _ => {
                        let name = asked.rsplit("::").next();
                        let mut matches = search_items::search(&asked_docs, name, None);
                        matches.extend(search(context, target, &asked_docs, name, None).await.0);
                        unknown_path(asked, matches)
                    }
                });
            };
            if visited.contains(&lead) || visited.len() >= MAX_CRATES {
                continue;
            }
            visited.push(lead.clone());
            let (krate, version, next_path) = lead;
            let Some((next, version)) =
                load_other(context, target, &krate, version.as_deref()).await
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

/// A crate to continue a lookup in: `(crate, version, path there)`.
type Lead = (String, Option<String>, String);

/// Where `err` says `path` continues, in the order to try. `None` when it
/// doesn't point to other crates.
fn leads(err: &Error, path: &str) -> Option<Vec<Lead>> {
    let lead = |replaced: &str, source_path: &str, krate: &str, version: &Option<String>| {
        let next_path = rebase(path, replaced, source_path)?;
        Some((krate.to_string(), version.clone(), next_path))
    };
    match err {
        Error::ExternalReexport {
            path: replaced,
            source_path,
            source_crate,
            source_version,
            ..
        } => Some(
            lead(replaced, source_path, source_crate, source_version)
                .into_iter()
                .collect(),
        ),
        Error::ExternalGlob { path, globs } => {
            // The glob's module path, without the name looked up in it.
            let module = path.rsplit_once("::").map_or("", |(module, _)| module);
            Some(
                globs
                    .iter()
                    .filter_map(|glob| {
                        lead(
                            module,
                            &glob.source_path,
                            &glob.source_crate,
                            &glob.source_version,
                        )
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// Malformed docs could point in circles with ever longer paths.
const MAX_CRATES: usize = 32;

/// Crates loaded at once while following re-exports: enough to overlap
/// downloads and decoding, without flooding docs.rs on a first search.
const PARALLEL_LOADS: usize = 8;

/// A crate that search reached through re-exports.
struct Visit {
    /// Its docs, `None` when they couldn't be loaded.
    loaded: Option<(Arc<LoadedDocs>, semver::Version)>,
    /// `(path there, path in the searched crate)` for every re-export of it.
    mappings: Vec<(String, String)>,
}

/// Searches the crates `docs` re-exports from, and theirs in turn (bevy ->
/// bevy_internal -> bevy_ecs), with the matches' paths mapped back:
/// `futures_util::future::join_all` is `futures::future::join_all`. Also the
/// re-exported crates whose docs couldn't be loaded.
///
/// Every crate reached is loaded once; reaching it again through another
/// re-export only adds paths. Crate dependencies have no cycles, so this
/// ends; `visited` also guards against malformed docs. The crates of one
/// level don't depend on each other and load in parallel.
pub(crate) async fn search(
    context: &Context,
    target: &str,
    docs: &LoadedDocs,
    query: Option<&str>,
    kind: Option<ItemKind>,
) -> (Vec<Match>, Vec<UnexpandedExternalGlob>) {
    let mut items = Vec::new();
    let mut visited: BTreeMap<(String, Option<String>), Visit> = BTreeMap::new();
    let mut level = source_crates(external_sources(docs), |p| vec![p.into()]);
    while !level.is_empty() {
        let mut new_crates: Vec<_> = level
            .iter()
            .map(|source| (source.krate.clone(), source.version.clone()))
            .filter(|key| !visited.contains_key(key))
            .collect();
        new_crates.sort();
        new_crates.dedup();
        let loaded: Vec<_> = futures_util::stream::iter(new_crates)
            .map(|(krate, version)| async move {
                let loaded = load_other(context, target, &krate, version.as_deref()).await;
                ((krate, version), loaded)
            })
            .buffer_unordered(PARALLEL_LOADS)
            .collect()
            .await;
        for (key, loaded) in loaded {
            visited.insert(
                key,
                Visit {
                    loaded,
                    mappings: Vec::new(),
                },
            );
        }

        let mut next = Vec::new();
        for source in level {
            let visit = visited
                .get_mut(&(source.krate, source.version))
                .expect("loaded above");
            let new: Vec<_> = source
                .mappings
                .into_iter()
                .filter(|m| !visit.mappings.contains(m))
                .collect();
            if let Some((other, _)) = &visit.loaded {
                next.extend(source_crates(external_sources(other), |p| {
                    map_paths(p, &new)
                }));
            }
            visit.mappings.extend(new);
        }
        level = next;
    }

    let mut unexpanded_external_globs = Vec::new();
    for ((krate, version), visit) in visited {
        let Some((other, loaded_version)) = visit.loaded else {
            unexpanded_external_globs.extend(visit.mappings.into_iter().map(|(_, prefix)| {
                UnexpandedExternalGlob {
                    prefix,
                    source_crate: krate.clone(),
                    source_version: version.clone(),
                }
            }));
            continue;
        };
        // `futures_util::future::join_all` is `futures::future::join_all`.
        for mut m in search_items::search(&other, query, kind) {
            let paths = map_paths(&m.path, &visit.mappings);
            m.reexport = Some(Reexport {
                source_crate: Some(krate.clone()),
                source_version: Some(loaded_version.to_string()),
                source_path: Some(m.path.clone()),
            });
            items.extend(
                paths
                    .into_iter()
                    .map(|path| search_items::Match { path, ..m.clone() }),
            );
        }
    }
    (items, unexpanded_external_globs)
}

/// Docs of another crate a crate re-exports from, for the same target.
/// `None` when its version is unknown or its docs can't be loaded.
pub(crate) async fn load_other(
    context: &Context,
    target: &str,
    krate: &str,
    version: Option<&str>,
) -> Option<(Arc<LoadedDocs>, semver::Version)> {
    // From a URL in the rustdoc JSON, which crate authors can set: it
    // becomes a cache path, so it gets the same checks as user input.
    let krate: CrateName = krate.parse().ok()?;
    let version = semver::Version::parse(version?).ok()?;
    let docs = get_docs(context, &krate, &version, Some(target))
        .await
        .ok()?;
    Some((docs, version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::get_docs::parse_rustdoc_json,
        test_utils::{docs_fixture, fixture},
    };
    use anyhow::Result;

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

    #[tokio::test]
    async fn local_paths_to_reexports_become_the_other_crates_path() -> Result<()> {
        // `pub use crate::future;` in `futures::prelude`, where `crate::future`
        // is `pub use futures_util::future;`.
        let mut docs = parse_rustdoc_json(fixture("axum_0.8.9.json.zst")?).await?;
        for item in docs.index.values_mut() {
            if let ItemEnum::Use(u) = &mut item.inner
                && u.source == "bytes::Bytes"
            {
                u.source = "crate::Bytes".to_string();
            }
        }
        let docs = LoadedDocs::new(docs, None, None, false).await?;
        let err = external_reexport(&docs, &["axum", "body", "Bytes"]).expect("re-export");
        let Error::ExternalReexport { source_path, .. } = &err else {
            panic!("expected ExternalReexport, got {err:?}");
        };
        assert_eq!(source_path, "bytes::bytes::Bytes");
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
