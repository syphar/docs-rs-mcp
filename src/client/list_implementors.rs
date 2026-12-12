use crate::{
    client::get_docs::LoadedDocs,
    client::{
        get_item::{external_target, find_item},
        items::full_path,
        render,
    },
    errors::Error,
};
use rustdoc_types::{ItemEnum, Type};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Implementor {
    /// Path of the implementing type when it's a named type (e.g.
    /// `"alloc::vec::Vec"`). `None` for references, tuples, generic params
    /// (blanket impls) and other unnamed types; `signature` covers those.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) type_path: Option<String>,
    /// The impl header as Rust source, e.g.
    /// `impl<'de, E> Deserializer<'de> for BoolDeserializer<E> where E: Error`.
    pub(crate) signature: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Implementors {
    /// `true` when other crates can't implement the trait, so this list is
    /// complete apart from blanket impls.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) sealed: bool,
    pub(crate) implementors: Vec<Implementor>,
}

/// List types that implement the trait at `trait_path`.
///
/// Limitations:
///   - Only implementors visible in *this* crate's rustdoc JSON are returned.
///     Foreign types implementing the trait elsewhere (e.g. impls in
///     downstream crates) are not enumerable here — that's a fundamental
///     limit of single-crate rustdoc JSON.
///   - Blanket impls (`impl<T: Bound> ThisTrait for T`) show up with the
///     blanket's `for_` (typically a generic param), so `type_path` will be
///     `None`; `signature` shows the bounds.
pub(crate) fn list_implementors(
    docs: &LoadedDocs,
    trait_path: &[&str],
) -> Result<Implementors, Error> {
    let (id, item) = find_item(docs, trait_path)?;
    let ItemEnum::Trait(t) = &item.inner else {
        return Err(Error::wrong_kind(trait_path, "trait"));
    };

    let mut out: Vec<Implementor> = t
        .implementations
        .iter()
        .filter_map(|impl_id| match &docs.index.get(impl_id)?.inner {
            ItemEnum::Impl(imp) => Some(implementor(docs, imp)),
            _ => None,
        })
        .collect();
    sort(&mut out);
    Ok(Implementors {
        sealed: docs.importable.is_sealed(&id),
        implementors: out,
    })
}

/// Impls in this crate of a trait it re-exports from another crate
/// (`tower::Service` is `pub use tower_service::Service`). The trait's own
/// docs, where the lookup continues, don't know about them.
pub(crate) fn implementors_of_reexport(docs: &LoadedDocs, trait_path: &[&str]) -> Vec<Implementor> {
    let Some(trait_id) = external_target(docs, trait_path) else {
        return Vec::new();
    };
    docs.index
        .values()
        .filter_map(|item| match &item.inner {
            ItemEnum::Impl(imp) if imp.trait_.as_ref().is_some_and(|t| t.id == trait_id) => {
                Some(implementor(docs, imp))
            }
            _ => None,
        })
        .collect()
}

fn implementor(docs: &LoadedDocs, imp: &rustdoc_types::Impl) -> Implementor {
    let type_path = match &imp.for_ {
        Type::ResolvedPath(p) => Some(full_path(docs, p)),
        _ => None,
    };
    Implementor {
        type_path,
        signature: render::name_crate(docs, render::impl_header(imp)),
    }
}

/// By type, then header; without duplicates.
pub(crate) fn sort(implementors: &mut Vec<Implementor>) {
    implementors.sort_by(|a, b| {
        a.type_path
            .cmp(&b.type_path)
            .then_with(|| a.signature.cmp(&b.signature))
    });
    implementors.dedup_by(|a, b| a.signature == b.signature && a.type_path == b.type_path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::docs_fixture;
    use anyhow::Result;

    #[tokio::test]
    async fn implementors_of_a_trait_reexported_from_another_crate() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        // `pub use axum_core::extract::FromRequestParts;`, implemented by axum's
        // extractors.
        let local = implementors_of_reexport(&docs, &["axum", "extract", "FromRequestParts"]);
        let types: Vec<_> = local
            .iter()
            .filter_map(|i| i.type_path.as_deref())
            .collect();
        assert!(types.contains(&"axum::extract::Query"), "{types:?}");
        assert!(implementors_of_reexport(&docs, &["axum", "handler", "Handler"]).is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn test_handler_implementors() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let path = ["axum", "handler", "Handler"];
        let implementors = list_implementors(&docs, &path)
            .expect("Handler trait exists")
            .implementors;

        // axum's Handler has impls (e.g. for F: FnOnce). Don't pin exact names —
        // just confirm we found some implementors.
        assert!(
            !implementors.is_empty(),
            "Handler should have at least one implementor"
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_non_trait_returns_none() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        // Router is a struct, not a trait.
        let path = ["axum", "routing", "Router"];
        assert_eq!(
            list_implementors(&docs, &path).unwrap_err().to_string(),
            "axum::routing::Router is not a trait"
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_unknown_trait_returns_none() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let path = ["axum", "no_such_trait"];
        assert!(matches!(
            list_implementors(&docs, &path),
            Err(Error::ItemNotFound(_))
        ));
        Ok(())
    }
}
