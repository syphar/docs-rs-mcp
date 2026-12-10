use crate::{
    client::{
        items::{path_of, resolve_through_uses, type_impls},
        render,
    },
    errors::Error,
    types::rustdoc_types::ItemKind,
};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use rmcp::schemars;
use rustdoc_types::{Id, Impl, ItemEnum};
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
    /// Canonical path of the item — may differ from the path the caller
    /// asked for (e.g. asking for `axum::Router` returns `axum::routing::Router`).
    pub(crate) path: String,
    pub(crate) kind: ItemKind,
    /// Rust source signature for functions and methods; `inner` is omitted then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) signature: Option<String>,
    /// Structured rustdoc representation — signature, generics, where-clauses,
    /// fields, variants, function decl, etc. Shape varies by `kind`; see the
    /// `rustdoc_types::ItemEnum` variants for the full schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) inner: Option<rustdoc_types::ItemEnum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) deprecation: Option<rustdoc_types::Deprecation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) span: Option<rustdoc_types::Span>,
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
    docs: &rustdoc_types::Crate,
    path: &[&str],
    verbosity: Verbosity,
) -> Result<ItemRecord, Error> {
    let (id, item) = find_item(docs, path)?;

    let canonical_path = path_of(docs, &id).unwrap_or_else(|| path.join("::"));

    let mut record = ItemRecord {
        id,
        name: item.name.clone(),
        path: canonical_path,
        kind: item.inner.item_kind().into(),
        signature: None,
        inner: None,
        deprecation: item.deprecation.clone(),
        span: item.span.clone(),
        attrs: item.attrs.clone(),
        docs: None,
        examples: Vec::new(),
    };

    match (&item.inner, &item.name) {
        (ItemEnum::Function(f), Some(name)) => record.signature = Some(render::function(name, f)),
        _ => record.inner = Some(item.inner.clone()),
    }

    if matches!(verbosity, Verbosity::Full)
        && let Some(d) = &item.docs
    {
        record.examples = extract_rust_code_blocks(d);
        record.docs = Some(d.clone());
    }

    Ok(record)
}

/// The item at `path`. Tries the canonical path first; falls back to walking
/// module children from the crate root (following `pub use` chains) so
/// re-export paths like `axum::Router` resolve to `axum::routing::Router`.
/// `ItemNotFound` for paths that don't resolve, or that resolve into another
/// crate (whose items aren't in this rustdoc JSON).
pub(crate) fn find_item<'a>(
    docs: &'a rustdoc_types::Crate,
    path: &[&str],
) -> Result<(Id, &'a rustdoc_types::Item), Error> {
    resolve_item(docs, path).ok_or_else(|| Error::ItemNotFound(path.join("::")))
}

pub(crate) fn resolve_item<'a>(
    docs: &'a rustdoc_types::Crate,
    path: &[&str],
) -> Option<(Id, &'a rustdoc_types::Item)> {
    // Fast path: direct canonical lookup.
    if let Some(id) = docs
        .paths
        .iter()
        .find_map(|(id, s)| (s.path == path).then_some(*id))
        && let Some(item) = docs.index.get(&id)
    {
        return Some((id, item));
    }
    // Slow path: walk from root, following `pub use` chains.
    if let Some(found) = walk_from_root(docs, path) {
        return Some(found);
    }
    // Methods, associated items and variants (`Type::method`,
    // `Trait::method`, `Enum::Variant`) aren't in `paths` or module children,
    // so look the last segment up on the parent item.
    let (name, parent) = path.split_last()?;
    if parent.is_empty() {
        return None;
    }
    let (_, parent) = resolve_item(docs, parent)?;
    find_member(docs, parent, name)
}

/// Find a member named `name` on a trait or type. For types, enum variants
/// come first, then inherent impls, then trait impls; blanket impls are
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
    match &parent.inner {
        ItemEnum::Trait(t) => return t.items.iter().find_map(named),
        ItemEnum::Enum(e) => {
            if let Some(found) = e.variants.iter().find_map(named) {
                return Some(found);
            }
        }
        _ => {}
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

fn walk_from_root<'a>(
    docs: &'a rustdoc_types::Crate,
    path: &[&str],
) -> Option<(Id, &'a rustdoc_types::Item)> {
    // Strip the leading crate-name segment if present.
    let crate_name = docs
        .paths
        .get(&docs.root)
        .and_then(|s| s.path.first())
        .map(String::as_str);
    let segments: &[&str] = if path.first() == crate_name.as_ref() {
        &path[1..]
    } else {
        path
    };

    let mut current = resolve_through_uses(docs, docs.index.get(&docs.root)?)?;
    for segment in segments {
        let ItemEnum::Module(m) = &current.inner else {
            return None;
        };
        let mut next = None;
        for child_id in &m.items {
            let child = docs.index.get(child_id)?;
            let name = match &child.inner {
                ItemEnum::Use(u) => Some(u.name.as_str()),
                _ => child.name.as_deref(),
            };
            if name == Some(segment) {
                next = resolve_through_uses(docs, child);
                break;
            }
        }
        current = next?;
    }
    Some((current.id, current))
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
    use crate::test_utils::docs_fixture;
    use anyhow::Result;
    use test_case::test_case;

    #[tokio::test]
    async fn test_canonical_path() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let path = ["axum", "routing", "Router"];
        let item = get_item(&docs, &path, Verbosity::Signature).expect("Router exists");
        assert_eq!(item.kind, ItemKind::Struct);
        assert_eq!(item.path, "axum::routing::Router");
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
        assert_eq!(item.path, "axum::routing::Router");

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
