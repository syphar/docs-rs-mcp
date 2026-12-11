use crate::{
    client::get_docs::LoadedDocs,
    client::{get_docs::TargetResolution, search_items},
    context::Context,
    tools::{DocsArgs, render_response},
    types::rustdoc_types::ItemKind,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque, btree_map::Entry},
    sync::Arc,
};

/// A crate that search reached through re-exports.
struct Visit {
    /// Its docs, `None` when they couldn't be loaded.
    loaded: Option<(Arc<LoadedDocs>, semver::Version)>,
    /// `(path there, path in the searched crate)` for every re-export of it.
    mappings: Vec<(String, String)>,
}

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct SearchItemsArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
    /// Optional search text matched against item names and paths
    /// (case-insensitive substring match). Omit to return all items
    /// (subject to `kind` and `limit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub(crate) query: Option<String>,
    /// Optional item kind filter, e.g. "struct", "enum", "trait", "function", "module".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long, value_enum)]
    pub(crate) kind: Option<ItemKind>,
    /// Maximum number of matches to return. Defaults to 20.
    #[serde(default = "default_limit")]
    #[arg(long, default_value_t = default_limit())]
    pub(crate) limit: usize,
}

fn default_limit() -> usize {
    20
}

#[derive(Debug, Serialize)]
struct SearchItemsResult {
    #[serde(flatten)]
    target: TargetResolution,
    items: Vec<search_items::Match>,
    /// Number of matches before `limit` was applied, so callers can tell
    /// whether `items` is complete.
    total_matches: usize,
    /// Crates re-exported from whose docs couldn't be loaded, so their items
    /// aren't in `items`. Call `search_items` against `source_crate` /
    /// `source_version` (resolve_version first if `source_version` is null).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unexpanded_external_globs: Vec<search_items::UnexpandedExternalGlob>,
}

#[tracing::instrument(
    name = "tool.search_items",
    skip(context),
    fields(
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        query = args.query.as_deref(),
        kind = ?args.kind,
        limit = args.limit,
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: SearchItemsArgs,
) -> Result<CallToolResult, McpError> {
    let docs = args.docs.load(context).await?;
    let query = args.query.as_deref();

    let mut items = search_items::search(&docs, query, args.kind);
    // Search the crates this one re-exports from, and theirs in turn (bevy ->
    // bevy_internal -> bevy_ecs), mapping the paths back:
    // `futures_util::future::join_all` is `futures::future::join_all`.
    // Every crate reached is loaded once; reaching it again through another
    // re-export only adds paths. Crate dependencies have no cycles, so this
    // ends; `visited` also guards against malformed docs.
    let mut visited: BTreeMap<(String, Option<String>), Visit> = BTreeMap::new();
    let mut queue: VecDeque<_> =
        search_items::source_crates(search_items::external_sources(&docs), |p| vec![p.into()])
            .into();
    while let Some(source) = queue.pop_front() {
        let visit = match visited.entry((source.krate.clone(), source.version.clone())) {
            Entry::Occupied(visit) => visit.into_mut(),
            Entry::Vacant(entry) => entry.insert(Visit {
                loaded: args
                    .docs
                    .load_other(context, &source.krate, source.version.as_deref())
                    .await,
                mappings: Vec::new(),
            }),
        };
        let new: Vec<_> = source
            .mappings
            .into_iter()
            .filter(|m| !visit.mappings.contains(m))
            .collect();
        if let Some((other, _)) = &visit.loaded {
            queue.extend(search_items::source_crates(
                search_items::external_sources(other),
                |p| search_items::map_paths(p, &new),
            ));
        }
        visit.mappings.extend(new);
    }

    let mut unexpanded_external_globs = Vec::new();
    for ((krate, version), visit) in visited {
        let Some((other, loaded_version)) = visit.loaded else {
            unexpanded_external_globs.extend(visit.mappings.into_iter().map(|(_, prefix)| {
                search_items::UnexpandedExternalGlob {
                    prefix,
                    source_crate: krate.clone(),
                    source_version: version.clone(),
                }
            }));
            continue;
        };
        // `futures_util::future::join_all` is `futures::future::join_all`.
        for mut m in search_items::search(&other, query, args.kind) {
            let paths = search_items::map_paths(&m.path, &visit.mappings);
            m.reexport = Some(search_items::Reexport {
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
    search_items::sort_matches(query, &mut items);
    items.dedup_by(|a, b| a.path == b.path && a.kind == b.kind);
    let total_matches = items.len();
    items.truncate(args.limit);

    render_response(SearchItemsResult {
        target: docs.target_resolution(),
        items,
        total_matches,
        unexpanded_external_globs,
    })
}
