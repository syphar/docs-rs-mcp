//! The paths an item can be imported by.
//!
//! Re-exports inside the crate (renames, globs, shadowing, private modules)
//! are resolved by `trustfall-rustdoc-adapter`, the engine behind
//! cargo-semver-checks. What it doesn't cover is added here: item kinds its
//! schema lacks (type aliases, primitives), and re-exports from other crates,
//! for which we only know where a `pub use` sits.

use crate::client::items::resolve_through_uses;
use rustdoc_types::{Crate, Id, ItemEnum, Module, Type, Visibility};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use trustfall::FieldValue;
use trustfall_rustdoc_adapter::{PackageIndex, RustdocAdapter};

const PATHS: &str = r#"
{
    Crate {
        item {
            ... on Importable {
                id @output
                importable_path {
                    path @output
                    deprecated @output
                }
            }
        }
    }
}"#;

const TRAITS: &str = r#"
{
    Crate {
        item {
            ... on Trait {
                id @output
                unconditionally_sealed @output
            }
        }
    }
}"#;

/// Stored in `docs_cache` together with the docs: a change to these fields
/// changes the cache's layout fingerprint, so old files aren't misread.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ImportablePaths {
    /// Shortest path first.
    by_id: HashMap<Id, Vec<String>>,
    /// A path can name several items: `axum::serve` is a function and a
    /// module. Modules come last.
    by_path: HashMap<String, Vec<Id>>,
    /// Paths under which a module's direct children are visible: its own
    /// paths, and those of modules that glob-import it.
    prefixes: HashMap<Id, Vec<String>>,
    /// The module each item sits in.
    parents: HashMap<Id, Id>,
    /// Paths that are deprecated: the item itself, or a module or re-export
    /// on the way to it.
    deprecated: HashSet<String>,
    /// Traits that other crates can't implement.
    sealed_traits: HashSet<Id>,
    /// `Parent::name` for methods, associated items and variants, under the
    /// parent's best path. `None` for members of impls on unnamed types
    /// (`impl Trait for &mut T`), which can't be looked up by path.
    members: HashMap<Id, Option<String>>,
}

impl ImportablePaths {
    pub(crate) fn new(docs: &Crate) -> Self {
        let mut out = Self::default();
        out.add_trustfall_paths(docs);
        out.add_prefixes(docs);
        out.add_unmodelled(docs);
        out.sort_and_index(docs);
        out.members = out.member_paths(docs);
        out
    }

    /// What the adapter knows: import paths and sealed traits.
    fn add_trustfall_paths(&mut self, docs: &Crate) {
        let index = PackageIndex::from_crate(docs);
        let adapter = RustdocAdapter::new(&index, None);
        for row in query(&adapter, PATHS) {
            let (Some(id), Some(path)) =
                (row_id(&row), row["path"].as_vec_with(FieldValue::as_str))
            else {
                continue;
            };
            let path = path.join("::");
            if row["deprecated"].as_bool() == Some(true) {
                self.deprecated.insert(path.clone());
            }
            self.by_id.entry(id).or_default().push(path);
        }
        self.sealed_traits = query(&adapter, TRAITS)
            .filter(|row| row["unconditionally_sealed"].as_bool() == Some(true))
            .filter_map(|row| row_id(&row))
            .collect();
    }

    /// Fills `parents` and `prefixes`; needs the modules' own paths.
    fn add_prefixes(&mut self, docs: &Crate) {
        for (module_id, m) in modules(docs) {
            for child in &m.items {
                self.parents.insert(*child, module_id);
            }
        }
        // Modules that glob-import a module, keyed by the imported module.
        let mut globbed_into: HashMap<Id, Vec<Id>> = HashMap::new();
        for (module_id, m) in modules(docs) {
            for child in m.items.iter().filter_map(|id| docs.index.get(id)) {
                if let ItemEnum::Use(u) = &child.inner
                    && u.is_glob
                    && let Some(target) = u.id
                {
                    globbed_into.entry(target).or_default().push(module_id);
                }
            }
        }
        for (module_id, _) in modules(docs) {
            let mut prefixes = Vec::new();
            self.collect_prefixes(module_id, &globbed_into, &mut HashSet::new(), &mut prefixes);
            prefixes.sort();
            prefixes.dedup();
            self.prefixes.insert(module_id, prefixes);
        }
    }

    /// Paths of what the adapter leaves out: kinds its schema lacks, and
    /// items re-exported by name from other crates. Needs `prefixes`.
    fn add_unmodelled(&mut self, docs: &Crate) {
        // shortcut: glob shadowing is ignored for the kinds trustfall doesn't
        // model, drop this once its schema has type aliases.
        for (module_id, m) in modules(docs) {
            for child in m.items.iter().filter_map(|id| docs.index.get(id)) {
                let (name, target) = match &child.inner {
                    // `pub use other_crate::Item;`: the adapter only sees this
                    // crate, so record where the item is visible here. Impls
                    // then name `axum::extract::FromRef`, not the path in
                    // axum_core (through private modules).
                    ItemEnum::Use(u)
                        if !u.is_glob
                            && child.visibility == Visibility::Public
                            && u.id.is_some_and(|id| !docs.index.contains_key(&id)) =>
                    {
                        for prefix in &self.prefixes[&module_id] {
                            self.by_id
                                .entry(u.id.unwrap())
                                .or_default()
                                .push(format!("{prefix}::{}", u.name));
                        }
                        continue;
                    }
                    ItemEnum::Use(u) if !u.is_glob => {
                        let Some(target) = resolve_through_uses(docs, child) else {
                            continue;
                        };
                        (u.name.as_str(), target)
                    }
                    ItemEnum::Use(_) => continue,
                    _ => match child.name.as_deref() {
                        Some(name) => (name, child),
                        None => continue,
                    },
                };
                if child.visibility != Visibility::Public || !unmodelled(&target.inner) {
                    continue;
                }
                for prefix in &self.prefixes[&module_id] {
                    self.by_id
                        .entry(target.id)
                        .or_default()
                        .push(format!("{prefix}::{name}"));
                }
            }
        }
    }

    /// Sorts `by_id` and builds `by_path` from it.
    fn sort_and_index(&mut self, docs: &Crate) {
        for (id, paths) in &mut self.by_id {
            paths.sort_by(|a, b| {
                a.matches("::")
                    .count()
                    .cmp(&b.matches("::").count())
                    .then(a.cmp(b))
            });
            paths.dedup();
            for path in paths.iter() {
                self.by_path.entry(path.clone()).or_default().push(*id);
            }
        }
        let is_module = |id: &Id| {
            matches!(
                docs.index.get(id).map(|i| &i.inner),
                Some(ItemEnum::Module(_))
            )
        };
        for ids in self.by_path.values_mut() {
            ids.sort_by_key(|id| (is_module(id), *id));
        }
    }

    fn member_paths(&self, docs: &Crate) -> HashMap<Id, Option<String>> {
        // Members of types and traits that can't be imported (in private
        // modules) get no path either; their canonical one isn't usable.
        let parent_path = |id: &Id| self.of(id).first().cloned();
        let mut out: HashMap<Id, Option<String>> = HashMap::new();
        for item in docs.index.values() {
            let (parent, members) = match &item.inner {
                ItemEnum::Trait(t) => (parent_path(&item.id), &t.items),
                ItemEnum::Enum(e) => (parent_path(&item.id), &e.variants),
                ItemEnum::Impl(imp) => match &imp.for_ {
                    // Impls on other crates' types (`impl Context for Option`)
                    // give `core::option::Option::context`, which no lookup
                    // resolves; the trait's own `Trait::method` covers them.
                    Type::ResolvedPath(p)
                        if imp.blanket_impl.is_none() && docs.index.contains_key(&p.id) =>
                    {
                        (parent_path(&p.id), &imp.items)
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

    /// The `Parent::member` path of a method, associated item or variant:
    /// `None` for other items, `Some(None)` for members that have no path.
    pub(crate) fn member_path(&self, id: &Id) -> Option<Option<&str>> {
        self.members.get(id).map(Option::as_deref)
    }

    fn collect_prefixes(
        &self,
        module: Id,
        globbed_into: &HashMap<Id, Vec<Id>>,
        seen: &mut HashSet<Id>,
        out: &mut Vec<String>,
    ) {
        if !seen.insert(module) {
            return;
        }
        out.extend(self.of(&module).iter().cloned());
        for importer in globbed_into.get(&module).into_iter().flatten() {
            self.collect_prefixes(*importer, globbed_into, seen, out);
        }
    }

    /// Paths `id` can be imported by, shortest first. Empty for items that
    /// can't be imported: members, impls, items only in private modules.
    pub(crate) fn of(&self, id: &Id) -> &[String] {
        self.by_id.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    /// Items importable as `path`, modules last.
    pub(crate) fn ids(&self, path: &str) -> &[Id] {
        self.by_path
            .get(path)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn is_deprecated(&self, path: &str) -> bool {
        self.deprecated.contains(path)
    }

    /// Whether other crates are prevented from implementing the trait `id`.
    pub(crate) fn is_sealed(&self, id: &Id) -> bool {
        self.sealed_traits.contains(id)
    }

    /// Paths under which the siblings of `child` are visible: where the
    /// module it sits in can be reached, directly or through a glob.
    pub(crate) fn prefixes_of_parent(&self, child: &Id) -> &[String] {
        self.parents
            .get(child)
            .and_then(|module| self.prefixes.get(module))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

fn modules(docs: &Crate) -> impl Iterator<Item = (Id, &Module)> {
    docs.index.values().filter_map(|item| match &item.inner {
        ItemEnum::Module(m) => Some((item.id, m)),
        _ => None,
    })
}

/// Item kinds that can be imported but aren't in trustfall's schema.
fn unmodelled(inner: &ItemEnum) -> bool {
    matches!(
        inner,
        ItemEnum::TypeAlias(_)
            | ItemEnum::TraitAlias(_)
            | ItemEnum::Primitive(_)
            | ItemEnum::ExternType
    )
}

type Row = BTreeMap<Arc<str>, FieldValue>;

fn query<'a>(adapter: &'a RustdocAdapter<'a>, query: &str) -> impl Iterator<Item = Row> + 'a {
    trustfall::execute_query(
        RustdocAdapter::schema(),
        Arc::new(adapter),
        query,
        Row::new(),
    )
    .expect("the query matches the adapter's schema")
}

fn row_id(row: &Row) -> Option<Id> {
    Some(Id(row["id"].as_str()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use crate::{
        client::{get_item::resolve_items, search_items::search},
        test_utils::docs_fixture,
        types::rustdoc_types::ItemKind,
    };
    use anyhow::Result;

    #[tokio::test]
    async fn lists_importable_paths_not_private_module_paths() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let (id, _) = resolve_items(&docs, &["axum", "Json"])[0];

        // The canonical `axum::json::Json` goes through a private module.
        assert_eq!(
            docs.importable.of(&id),
            ["axum::Json", "axum::extract::Json", "axum::response::Json"]
        );
        // Still accepted: our own output prints canonical paths.
        assert_eq!(resolve_items(&docs, &["axum", "json", "Json"])[0].0, id);
        Ok(())
    }

    #[tokio::test]
    async fn path_shared_by_function_and_module_lists_the_module_last() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let kinds: Vec<ItemKind> = resolve_items(&docs, &["axum", "serve"])
            .into_iter()
            .map(|(_, item)| item.inner.item_kind().into())
            .collect();
        assert_eq!(kinds, [ItemKind::Function, ItemKind::Module]);
        Ok(())
    }

    #[tokio::test]
    async fn type_aliases_are_importable() -> Result<()> {
        // trustfall's schema has no type aliases; we add them.
        let docs = docs_fixture("anyhow_1.0.100.json.zst").await?;
        let (id, _) = resolve_items(&docs, &["anyhow", "Result"])[0];
        assert_eq!(docs.importable.of(&id), ["anyhow::Result"]);
        Ok(())
    }

    /// The adapter is built for format 61; older formats reach it after our
    /// upgrade step. It must still find every public item.
    #[tokio::test]
    #[test_case::test_case("anyhow_1.0.98.json.zst")]
    #[test_case::test_case("ravif_0.12.0.json.zst")]
    #[test_case::test_case("ra-ap-rustc_lexer_0.118.0.json.zst")]
    #[test_case::test_case("oxc_span_0.74.0.json.zst")]
    #[test_case::test_case("rand_0.9.2.json.zst")]
    #[test_case::test_case("anyhow_1.0.100.json.zst")]
    #[test_case::test_case("uuid_1.23.4.json.zst")]
    #[test_case::test_case("axum_0.8.9.json.zst")]
    async fn every_public_root_item_is_importable(fixture: &str) -> Result<()> {
        let docs = docs_fixture(fixture).await?;
        let rustdoc_types::ItemEnum::Module(root) = &docs.index[&docs.root].inner else {
            panic!("root is a module");
        };
        let missing: Vec<_> = root
            .items
            .iter()
            .map(|id| &docs.index[id])
            .filter(|item| {
                item.visibility == rustdoc_types::Visibility::Public
                    && item.name.is_some()
                    && !matches!(
                        item.inner,
                        rustdoc_types::ItemEnum::Use(_) | rustdoc_types::ItemEnum::Impl(_)
                    )
            })
            .filter(|item| docs.importable.of(&item.id).is_empty())
            .map(|item| item.name.clone())
            .collect();
        assert!(missing.is_empty(), "not importable: {missing:?}");
        Ok(())
    }

    #[tokio::test]
    async fn items_from_other_crates_get_the_local_reexport_path() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let (id, _) = docs
            .paths
            .iter()
            .find(|(_, s)| s.path.join("::") == "axum_core::extract::from_ref::FromRef")
            .expect("FromRef is referenced");
        assert_eq!(
            crate::client::items::best_path(&docs, id).as_deref(),
            Some("axum::extract::FromRef")
        );
        Ok(())
    }

    #[tokio::test]
    async fn sealed_traits() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let sealed = |path: &[&str]| docs.importable.is_sealed(&resolve_items(&docs, path)[0].0);
        // Has a private `Sealed` supertrait.
        assert!(sealed(&["axum", "middleware", "IntoMapRequestResult"]));
        assert!(!sealed(&["axum", "handler", "Handler"]));
        Ok(())
    }

    #[tokio::test]
    async fn items_in_deprecated_modules_are_deprecated() -> Result<()> {
        let docs = docs_fixture("rand_0.9.2.json.zst").await?;
        let results = search(&docs, Some("StepRng"), Some(ItemKind::Struct));
        assert_eq!(results[0].path, "rand::rngs::mock::StepRng");
        assert!(results[0].deprecated);
        Ok(())
    }
}
