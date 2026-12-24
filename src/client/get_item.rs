use crate::{
    client::{
        get_docs::LoadedDocs,
        items::{best_path, type_impls},
        reexports::external_reexport,
        render,
        search_items::{self, Match},
    },
    errors::Error,
    types::rustdoc_types::ItemKind,
};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use rmcp::schemars;
use rustdoc_types::{Id, Impl, ItemEnum, StructKind, VariantKind};
use serde::{Deserialize, Serialize};

#[derive(
    Default,
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Deserialize,
    Serialize,
    schemars::JsonSchema,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
#[schemars(rename_all = "snake_case")]
pub(crate) enum Verbosity {
    /// Structured signature, generics, fields/variants only. No docs, no
    /// examples. Cheap when you just want to know the shape of an item.
    Signature,
    /// Everything: signature + the item's doc string + Rust code blocks
    /// extracted from the docs.
    #[default]
    Full,
}

#[derive(Debug, Serialize)]
pub(crate) struct ItemRecord {
    pub(crate) id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// The shortest path the item can be imported by — may differ from the
    /// path the caller asked for (`axum::routing::Router` returns `axum::Router`).
    pub(crate) path: String,
    pub(crate) kind: ItemKind,
    /// Rust source: the signature of functions, the declaration of structs,
    /// enums, unions, traits, aliases, constants, statics, macros, variants,
    /// fields and associated items. `inner` is omitted then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) signature: Option<String>,
    /// Structured rustdoc representation — signature, generics, where-clauses,
    /// fields, variants, function decl, etc. Shape varies by `kind`; see the
    /// `rustdoc_types::ItemEnum` variants for the full schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) inner: Option<rustdoc_types::ItemEnum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) deprecation: Option<rustdoc_types::Deprecation>,
    /// `true` for a trait that other crates can't implement.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) sealed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) span: Option<rustdoc_types::Span>,
    /// What the item needs to be available, from its `#[doc(cfg(...))]`:
    /// `feature = "process"`, `all(unix, feature = "net")`. Only set when the
    /// crate documents it on the item itself, not on a parent module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cfg: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) attrs: Vec<rustdoc_types::Attribute>,
    /// Raw doc string from `///` comments. Only present when `verbosity = "full"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) docs: Option<String>,
    /// Rust code blocks (fenced or indented) extracted from `docs`. Only present when
    /// `verbosity = "full"`. Blocks tagged with non-Rust languages
    /// (e.g. ```text```) are skipped; rustdoc attributes (`ignore`, `no_run`,
    /// `should_panic`, `compile_fail`, `editionXXXX`) are treated as Rust.
    /// Hidden doctest lines starting with `#` are kept verbatim.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) examples: Vec<String>,
}

/// Look up a single item by its fully-qualified path, see [`find_item`].
pub(crate) fn get_item(
    docs: &LoadedDocs,
    path: &[&str],
    verbosity: Verbosity,
) -> Result<ItemRecord, Error> {
    let (id, item) = find_item(docs, path)?;

    let canonical_path = best_path(docs, &id).unwrap_or_else(|| path.join("::"));

    let mut record = ItemRecord {
        id,
        name: item.name.clone(),
        path: canonical_path,
        kind: item.inner.item_kind().into(),
        signature: None,
        inner: None,
        deprecation: item.deprecation.clone(),
        sealed: docs.importable.is_sealed(&id),
        span: item.span.clone(),
        cfg: doc_cfg(&item.attrs),
        attrs: item
            .attrs
            .iter()
            .filter(|attr| !is_hidden(attr))
            .cloned()
            .collect(),
        docs: None,
        examples: Vec::new(),
    };

    record.signature = match (&item.inner, &item.name) {
        (ItemEnum::Function(f), Some(name)) => Some(render::function(name, f)),
        _ => render::declaration(docs, item),
    }
    .map(|signature| render::name_crate(docs, signature));
    if record.signature.is_none() {
        record.inner = Some(item.inner.clone());
    }

    if matches!(verbosity, Verbosity::Full)
        && let Some(d) = &item.docs
    {
        record.examples = extract_rust_code_blocks(d);
        record.docs = Some(d.clone());
    }

    Ok(record)
}

/// Attributes `attrs` leaves out: `#[doc(cfg(...))]`, summed up in
/// `ItemRecord::cfg`, and rustc's internal forms, which depending on the
/// format are `#[attr = Inline(Hint)]` or `#[<cfg>(...)]`: compiler records
/// like `CfgTrace`, `LintCheck` or `OnUnimplemented`, which rustdoc's HTML
/// doesn't show either. Also rustdoc's own settings for doctests and cfg
/// display (`#[doc(test(...))]`, `#[doc(auto_cfg(...))]`).
fn is_hidden(attr: &rustdoc_types::Attribute) -> bool {
    const HIDDEN: &[&str] = &[
        "#[doc(cfg(",
        "#[doc(test(",
        "#[doc(auto_cfg",
        "#[<",
        "#[attr = ",
    ];
    matches!(attr, rustdoc_types::Attribute::Other(s)
        if HIDDEN.iter().any(|prefix| s.starts_with(prefix)))
}

/// `X` from `#[doc(cfg(X))]`; several are combined with `all(...)`.
fn doc_cfg(attrs: &[rustdoc_types::Attribute]) -> Option<String> {
    let cfgs: Vec<&str> = attrs
        .iter()
        .filter_map(|attr| match attr {
            rustdoc_types::Attribute::Other(s) => s.strip_prefix("#[doc(cfg(")?.strip_suffix("))]"),
            _ => None,
        })
        .collect();
    match cfgs.as_slice() {
        [] => None,
        [cfg] => Some(cfg.to_string()),
        _ => Some(format!("all({})", cfgs.join(", "))),
    }
}

/// The item at `path`: any path it can be imported by (`axum::Router`),
/// rustdoc's canonical path (`axum::routing::Router`), or `Parent::member`
/// for methods, associated items and variants. `ExternalReexport` for paths
/// that lead into another crate (whose items aren't in this rustdoc JSON),
/// `ItemNotFound` for the rest.
pub(crate) fn find_item<'a>(
    docs: &'a LoadedDocs,
    path: &[&str],
) -> Result<(Id, &'a rustdoc_types::Item), Error> {
    resolve_item(docs, path).ok_or_else(|| not_found(docs, path))
}

/// The error for a `path` that doesn't resolve: a pointer to the other
/// crate when the path, or a parent of it (`axum::body::Bytes::len`), is a
/// `pub use other_crate::Item;`.
pub(crate) fn not_found(docs: &LoadedDocs, path: &[&str]) -> Error {
    // Only the segment right after the longest part that resolves can lead
    // into another crate: `axum::body` resolves, `axum::body::Bytes` doesn't.
    let resolved = (1..path.len())
        .rev()
        .find(|&len| resolve_item(docs, &path[..len]).is_some())
        .unwrap_or(0);
    let unresolved = &path[..=resolved];
    if let Some(err) = missing_from_json(docs, unresolved) {
        return err;
    }
    external_reexport(docs, unresolved).unwrap_or_else(|| {
        let krate = docs
            .index
            .get(&docs.root)
            .and_then(|root| root.name.as_deref());
        match krate {
            // `Mutex` instead of `tokio::sync::Mutex`.
            Some(krate) if resolved == 0 && path.first() != Some(&krate) => {
                Error::ItemNotFound(format!(
                    "{}; paths start with the crate name ({krate}::...), and search_items \
                     finds an item's path by name",
                    path.join("::")
                ))
            }
            _ => {
                let name = path.last().copied().unwrap_or_default();
                unknown_path(
                    &path.join("::"),
                    search_items::search(docs, Some(name), None),
                )
            }
        }
    })
}

/// The error for a `pub use` whose target rustdoc left out of the JSON
/// altogether (`tokio::net::UnixDatagram`): the path is right.
fn missing_from_json(docs: &LoadedDocs, path: &[&str]) -> Option<Error> {
    let (name, parent) = path.split_last()?;
    resolve_items(docs, parent)
        .into_iter()
        .filter_map(|(_, item)| match &item.inner {
            ItemEnum::Module(m) => Some(m),
            _ => None,
        })
        .flat_map(|m| &m.items)
        .find_map(|id| match &docs.index.get(id)?.inner {
            ItemEnum::Use(u)
                if !u.is_glob
                    && u.name == *name
                    && u.id.is_some_and(|id| {
                        !docs.index.contains_key(&id) && !docs.paths.contains_key(&id)
                    }) =>
            {
                Some(Error::MissingFromRustdocJson {
                    path: path.join("::"),
                    source_path: u.source.clone(),
                })
            }
            _ => None,
        })
}

/// The error for a path nothing is found at, naming up to three of the
/// `matches` with the same name (any case): the type that lives in
/// `crate::page` when `crate::Keyboard` was asked for.
pub(crate) fn unknown_path(asked: &str, mut matches: Vec<Match>) -> Error {
    let mut segments = asked.rsplit("::");
    let name = segments.next().unwrap_or_default();
    let parent = segments.next();
    matches.retain(|found| found.name.eq_ignore_ascii_case(name));
    search_items::sort_matches(Some(name), &mut matches);
    matches.dedup_by(|a, b| a.path == b.path);
    // The same case first, then `Commands::spawn` before other types' `spawn`.
    matches.sort_by_key(|found| (found.name != name, found.path.rsplit("::").nth(1) != parent));
    let suggestions: Vec<_> = matches
        .into_iter()
        .take(3)
        .map(|found| found.path)
        .collect();
    Error::ItemNotFound(if suggestions.is_empty() {
        format!("{asked}; search_items finds an item's path by name")
    } else {
        format!(
            "{asked}; did you mean {}? search_items finds more. rustdoc's JSON leaves out \
             `#[doc(hidden)]` re-exports, as in some preludes, so the path can still be valid",
            suggestions.join(", ")
        )
    })
}

pub(crate) fn resolve_item<'a>(
    docs: &'a LoadedDocs,
    path: &[&str],
) -> Option<(Id, &'a rustdoc_types::Item)> {
    resolve_items(docs, path).into_iter().next()
}

/// All items at `path`: a path can name a function and a module. Modules
/// come last.
pub(crate) fn resolve_items<'a>(
    docs: &'a LoadedDocs,
    path: &[&str],
) -> Vec<(Id, &'a rustdoc_types::Item)> {
    let item = |id: &Id| docs.index.get(id).map(|item| (*id, item));
    let importable: Vec<_> = docs
        .importable
        .ids(&path.join("::"))
        .iter()
        .filter_map(item)
        .collect();
    if !importable.is_empty() {
        return importable;
    }
    // Canonical paths can go through private modules, so they aren't all
    // importable, but our own output uses them.
    let mut canonical: Vec<_> = docs
        .paths
        .iter()
        .filter(|(_, summary)| summary.path == path)
        .filter_map(|(id, _)| item(id))
        .collect();
    if !canonical.is_empty() {
        canonical.sort_by_key(|(id, _)| *id);
        return canonical;
    }
    // Methods, associated items, variants and fields (`Type::method`,
    // `Trait::method`, `Enum::Variant`, `Struct::field`) have no path of their own, so look
    // the last segment up on the parent item.
    let Some((name, parent)) = path.split_last().filter(|(_, parent)| !parent.is_empty()) else {
        return Vec::new();
    };
    // A path can name two parents (a struct and a type alias of the same name).
    resolve_items(docs, parent)
        .into_iter()
        .find_map(|(_, parent)| find_member(docs, parent, name))
        .into_iter()
        .collect()
}

/// Find a member named `name` on a trait or type. For types, fields and
/// enum variants come first, then inherent impls, then trait impls; blanket impls are
/// skipped.
fn find_member<'a>(
    docs: &'a rustdoc_types::Crate,
    parent: &rustdoc_types::Item,
    name: &str,
) -> Option<(Id, &'a rustdoc_types::Item)> {
    let named = |id: &Id| {
        docs.index
            .get(id)
            .filter(|item| item.name.as_deref() == Some(name))
            .map(|item| (*id, item))
    };
    // Fields (`Parts::headers`, tuple fields by index), then impl members.
    let fields: Vec<&Id> = match &parent.inner {
        ItemEnum::Trait(t) => return t.items.iter().find_map(named),
        ItemEnum::Enum(e) => e.variants.iter().collect(),
        ItemEnum::Struct(s) => match &s.kind {
            StructKind::Plain { fields, .. } => fields.iter().collect(),
            StructKind::Tuple(fields) => fields.iter().flatten().collect(),
            StructKind::Unit => Vec::new(),
        },
        ItemEnum::Union(u) => u.fields.iter().collect(),
        ItemEnum::Variant(v) => {
            return match &v.kind {
                VariantKind::Struct { fields, .. } => fields.iter().find_map(named),
                VariantKind::Tuple(fields) => fields.iter().flatten().find_map(named),
                VariantKind::Plain => None,
            };
        }
        _ => Vec::new(),
    };
    if let Some(found) = fields.into_iter().find_map(named) {
        return Some(found);
    }
    let impls: Vec<&Impl> = type_impls(docs, parent)?
        .filter(|imp| imp.blanket_impl.is_none())
        .collect();
    let inherent = impls.iter().filter(|imp| imp.trait_.is_none());
    let trait_impls = impls.iter().filter(|imp| imp.trait_.is_some());
    inherent
        .chain(trait_impls)
        .find_map(|imp| imp.items.iter().find_map(named))
}

/// Rust code blocks in `docs`, the way rustdoc finds doctests: fenced blocks
/// with a Rust (or empty) info string, and indented blocks.
fn extract_rust_code_blocks(docs: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for event in Parser::new(docs) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let is_rust = match &kind {
                    CodeBlockKind::Indented => true,
                    CodeBlockKind::Fenced(info) => is_rust_info_string(info),
                };
                current = is_rust.then(String::new);
            }
            Event::Text(text) => {
                if let Some(block) = &mut current {
                    block.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(block) = current.take()
                    && !block.trim().is_empty()
                {
                    out.push(block);
                }
            }
            _ => {}
        }
    }
    out
}

/// rustdoc-known per-block attributes that don't change the language.
const RUSTDOC_ATTRS: &[&str] = &[
    "ignore",
    "no_run",
    "should_panic",
    "compile_fail",
    "test_harness",
    "edition2015",
    "edition2018",
    "edition2021",
    "edition2024",
    "standalone_crate",
    "standalone",
];

fn is_rust_info_string(info: &str) -> bool {
    let info = info.trim();
    if info.is_empty() {
        return true;
    }
    let tokens: Vec<&str> = info
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.contains(&"rust") {
        return true;
    }
    tokens.iter().all(|t| RUSTDOC_ATTRS.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::get_docs::parse_rustdoc_json,
        test_utils::{docs_fixture, fixture},
    };
    use anyhow::Result;
    use test_case::test_case;

    #[tokio::test]
    async fn paths_without_the_crate_name_get_a_hint() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let err = get_item(&docs, &["Router"], Verbosity::Signature).unwrap_err();
        assert!(
            err.to_string()
                .contains("paths start with the crate name (axum::...)"),
            "{err}"
        );
        // With the crate name, a missing item points to `search_items`.
        let err = get_item(&docs, &["axum", "Nope"], Verbosity::Signature).unwrap_err();
        assert_eq!(
            err.to_string(),
            "item not found: axum::Nope; search_items finds an item's path by name"
        );
        // An item that exists under another path is named.
        let err = get_item(&docs, &["axum", "Route"], Verbosity::Signature).unwrap_err();
        assert!(
            err.to_string()
                .contains("did you mean axum::routing::Route"),
            "{err}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn modules_render_as_pub_mod() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let item = get_item(&docs, &["axum", "extract"], Verbosity::Signature)?;
        assert_eq!(item.signature.as_deref(), Some("pub mod extract;"));
        assert!(item.inner.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn proc_macros_render_as_their_usage() -> Result<()> {
        let docs = docs_fixture("thiserror-impl_2.0.17.json.zst").await?;
        let item = get_item(&docs, &["thiserror_impl", "Error"], Verbosity::Signature)?;
        assert_eq!(
            item.signature.as_deref(),
            Some(
                "#[derive(Error)] // helper attributes: #[backtrace], #[error], #[from], #[source]"
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn methods_from_impls_on_a_type_alias() -> Result<()> {
        // `impl RequestExt for Request`, where `Request` is
        // `pub type Request<T = Body> = http::Request<T>`.
        let docs = docs_fixture("axum-core_0.5.6.json.zst").await?;
        let item = get_item(
            &docs,
            &["axum_core", "extract", "Request", "extract"],
            Verbosity::Signature,
        )?;
        assert_eq!(item.path, "axum_core::extract::Request::extract");
        Ok(())
    }

    #[test]
    fn cfg_attributes_become_the_cfg_field_and_internal_ones_go() {
        use rustdoc_types::Attribute::Other;
        let attrs = [
            Other("#[attr = CfgTrace([NameValue { name: \"feature\", span: x }])]".into()),
            Other("#[<cfg>(feature = \"process\")]".into()),
            Other("#[<cfg_attr_trace>(docsrs, doc(cfg(feature = \"process\")))]".into()),
            Other("#[doc(cfg(feature = \"process\"))]".into()),
            Other("#[doc(cfg(unix))]".into()),
            Other("#[attr = CfgAttrTrace]".into()),
            Other("#[attr = Inline(Hint)]".into()),
            Other("#[doc(alias = \"uds\")]".into()),
            Other("macro_export".into()),
            Other("#[doc(test(no_crate_inject))]".into()),
        ];
        assert_eq!(
            doc_cfg(&attrs).as_deref(),
            Some("all(feature = \"process\", unix)")
        );
        let kept: Vec<_> = attrs.iter().filter(|attr| !is_hidden(attr)).collect();
        assert_eq!(
            kept,
            [
                &Other("#[doc(alias = \"uds\")]".into()),
                &Other("macro_export".into())
            ]
        );
        assert_eq!(doc_cfg(&attrs[..1]), None);
    }

    #[tokio::test]
    async fn paths_behind_external_globs_name_the_source() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        // `axum::extract::rejection` has `pub use axum_core::extract::rejection::*`.
        let err =
            find_item(&docs, &["axum", "extract", "rejection", "BytesRejection"]).unwrap_err();
        let Error::ExternalGlob { globs, .. } = &err else {
            panic!("expected ExternalGlob, got {err:?}");
        };
        assert_eq!(globs.len(), 1);
        assert_eq!(globs[0].source_crate, "axum-core");
        // A missing module stays not-found, even though the crate root has globs
        // further up.
        let err = find_item(&docs, &["axum", "Nope", "x"]).unwrap_err();
        assert!(matches!(err, Error::ItemNotFound(_)), "{err:?}");
        Ok(())
    }

    #[tokio::test]
    async fn items_missing_from_the_json_are_not_called_unknown() -> Result<()> {
        // rustdoc leaves `tokio::net::UnixDatagram` out, but not its `pub use`.
        let mut docs = parse_rustdoc_json(fixture("axum_0.8.9.json.zst")?).await?;
        let router = docs
            .index
            .values()
            .find_map(|item| match &item.inner {
                ItemEnum::Use(u) if u.name == "Router" => u.id,
                _ => None,
            })
            .expect("pub use of Router");
        docs.index.remove(&router);
        docs.paths.remove(&router);
        let docs = LoadedDocs::new(docs, None, None, false).await?;
        for path in [&["axum", "Router"][..], &["axum", "Router", "new"]] {
            let err = find_item(&docs, path).unwrap_err().to_string();
            assert!(
                err.starts_with("axum::Router exists") && err.contains("rustdoc JSON"),
                "{err}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn reexports_from_other_crates_name_the_source() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        for path in [
            &["axum", "body", "Bytes"][..],
            &["axum", "body", "Bytes", "len"],
        ] {
            let err = find_item(&docs, path).unwrap_err();
            let Error::ExternalReexport {
                path,
                source_path,
                source_crate,
                ..
            } = &err
            else {
                panic!("expected ExternalReexport, got {err:?}");
            };
            assert_eq!(path, "axum::body::Bytes");
            assert_eq!(source_path, "bytes::Bytes");
            assert_eq!(source_crate, "bytes");
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_canonical_path() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        // Canonical paths are accepted, but the shortest importable path is reported.
        let path = ["axum", "routing", "Router"];
        let item = get_item(&docs, &path, Verbosity::Signature).expect("Router exists");
        assert_eq!(item.kind, ItemKind::Struct);
        assert_eq!(item.path, "axum::Router");
        assert!(item.docs.is_none(), "signature verbosity skips docs");

        Ok(())
    }

    #[tokio::test]
    async fn test_reexport_path_walks() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        // `axum::Router` is a re-export; canonical is `axum::routing::Router`.
        let path = ["axum", "Router"];
        let item = get_item(&docs, &path, Verbosity::Signature).expect("Router via re-export");
        assert_eq!(item.kind, ItemKind::Struct);
        assert_eq!(item.path, "axum::Router");

        Ok(())
    }

    #[tokio::test]
    async fn test_full_extracts_examples() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        // Multipart's docs contain a Rust example block.
        let path = ["axum", "extract", "multipart", "Multipart"];
        let item = get_item(&docs, &path, Verbosity::Full).expect("Multipart exists");
        assert!(item.docs.is_some(), "full verbosity includes docs");
        assert_eq!(
            item.examples.len(),
            1,
            "Multipart's docs should contain one Rust code block"
        );
        assert!(item.examples[0].contains("Multipart"));

        Ok(())
    }

    #[tokio::test]
    #[test_case(&["axum", "routing", "Router", "route"], ItemKind::Function; "inherent method")]
    #[test_case(&["axum", "Router", "route"], ItemKind::Function; "method via re-exported type")]
    #[test_case(&["axum", "routing", "Router", "clone"], ItemKind::Function; "trait impl method")]
    #[test_case(&["axum", "handler", "Handler", "call"], ItemKind::Function; "trait method")]
    async fn test_member_paths(path: &[&str], kind: ItemKind) -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let item = get_item(&docs, path, Verbosity::Signature).expect("member resolves");
        assert_eq!(item.kind, kind);
        assert_eq!(item.name.as_deref(), path.last().copied());

        Ok(())
    }

    #[tokio::test]
    async fn test_member_of_impl_for_another_type_returns_none() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        // `impl Sink<Message> for WebSocket` is in `Message`'s impl list.
        let path = ["axum", "extract", "ws", "Message", "poll_ready"];
        assert!(matches!(
            get_item(&docs, &path, Verbosity::Signature),
            Err(Error::ItemNotFound(_))
        ));

        Ok(())
    }

    #[tokio::test]
    async fn test_unknown_path_returns_none() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let path = ["axum", "no_such_thing"];
        assert!(matches!(
            get_item(&docs, &path, Verbosity::Signature),
            Err(Error::ItemNotFound(_))
        ));

        Ok(())
    }

    #[test]
    fn test_code_block_extraction() {
        let docs = r#"
Some text.

```rust
let x = 1;
```

```text
not rust
```

```
fn implicit_rust() {}
```

```ignore
fn ignored_but_rust() {}
```
"#;
        let blocks = extract_rust_code_blocks(docs);
        assert_eq!(blocks.len(), 3);
        assert!(blocks[0].contains("let x = 1;"));
        assert!(blocks[1].contains("implicit_rust"));
        assert!(blocks[2].contains("ignored_but_rust"));
    }

    #[test]
    fn test_code_block_extraction_edge_cases() {
        let docs = r#"
~~~rust
let tilde = 1;
~~~

````rust
/// ```
/// nested
/// ```
fn outer() {}
````

Indented:

    let indented = 1;

```text
```rust
still text
```
"#;
        assert_eq!(
            extract_rust_code_blocks(docs),
            vec![
                "let tilde = 1;\n",
                "/// ```\n/// nested\n/// ```\nfn outer() {}\n",
                "let indented = 1;\n",
            ]
        );
    }
}
