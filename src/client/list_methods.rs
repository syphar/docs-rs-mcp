use crate::{
    client::get_docs::LoadedDocs,
    client::{
        get_item::find_item,
        items::{full_path, summary_of, type_impls},
        render,
    },
    errors::Error,
    types::rustdoc_types::ItemKind,
};
use rustdoc_types::{ItemEnum, Type};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Method {
    pub(crate) name: String,
    pub(crate) kind: ItemKind,
    /// The method's signature as Rust source, e.g. `fn route(self, path: &str, ..) -> Self`.
    pub(crate) signature: String,
    /// `Some(trait_path)` when the method comes from a trait impl
    /// (e.g. `"core::clone::Clone"`); `None` for inherent methods. Uses the
    /// trait's full path when rustdoc knows it, so same-named traits differ.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) via_trait: Option<String>,
    /// First paragraph of the method's doc comment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) summary: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) deprecated: bool,
}

/// List inherent + trait-impl methods on the struct, enum, union or primitive
/// at `type_path`.
/// Methods of primitives aren't found: their impls aren't `ResolvedPath`s.
///
/// Limitations:
///   - Blanket impls (`impl<T: Trait> Foo for T`) are skipped — their `for_`
///     isn't a concrete type path so we can't reliably attribute them.
///   - Default trait methods that the impl doesn't override aren't repeated
///     here; call `get_item` on the trait to see them.
///   - Only function-shaped items are returned (no associated consts/types).
pub(crate) fn list_methods(docs: &LoadedDocs, type_path: &[&str]) -> Result<Vec<Method>, Error> {
    let (type_id, item) = find_item(docs, type_path)?;
    let impls = type_impls(docs, item).ok_or_else(|| Error::not_a_type(type_path, item))?;

    let mut methods: Vec<Method> = Vec::new();
    for imp in impls {
        // rustdoc copies blanket impls (`impl<T> Into<U> for T`) onto every
        // type with `for_` set to the concrete type; `blanket_impl` marks them.
        if imp.blanket_impl.is_some() {
            continue;
        }
        // Methods of impls for `&Type` aren't the type's own.
        match &imp.for_ {
            Type::ResolvedPath(p) if p.id == type_id => {}
            _ => continue,
        }
        let via_trait = imp.trait_.as_ref().map(|t| full_path(docs, t));
        for method_id in &imp.items {
            let Some(method) = docs.index.get(method_id) else {
                continue;
            };
            let ItemEnum::Function(f) = &method.inner else {
                continue;
            };
            let Some(name) = method.name.clone() else {
                continue;
            };
            methods.push(Method {
                name,
                kind: method.inner.item_kind().into(),
                signature: render::name_crate(
                    docs,
                    render::function(method.name.as_deref().unwrap_or_default(), f),
                ),
                via_trait: via_trait.clone(),
                summary: summary_of(method),
                deprecated: method.deprecation.is_some(),
            });
        }
    }

    methods.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.via_trait.cmp(&b.via_trait))
    });
    Ok(methods)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::docs_fixture;
    use anyhow::Result;

    #[tokio::test]
    async fn lists_methods_of_impls_on_a_type_alias() -> anyhow::Result<()> {
        let docs = docs_fixture("axum-core_0.5.6.json.zst").await?;
        let methods = list_methods(&docs, &["axum_core", "extract", "Request"])?;
        let names: Vec<_> = methods.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"extract_parts"), "{names:?}");
        assert!(names.contains(&"from_request"), "{names:?}");
        Ok(())
    }

    #[tokio::test]
    async fn test_list_router_methods() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let path = ["axum", "routing", "Router"];
        let methods = list_methods(&docs, &path).expect("Router exists");

        // Methods we'd expect any axum 0.x Router to have.
        let by_name = |n: &str| methods.iter().find(|m| m.name == n);
        assert!(by_name("new").is_some(), "Router::new exists");
        assert!(by_name("route").is_some(), "Router::route exists");
        assert!(by_name("nest").is_some(), "Router::nest exists");
        assert!(by_name("with_state").is_some(), "Router::with_state exists");

        // Inherent methods have no via_trait.
        assert!(by_name("new").unwrap().via_trait.is_none());

        // Sanity: at least some methods came from trait impls (e.g. Clone, Default).
        assert!(methods.iter().any(|m| m.via_trait.is_some()));

        // Blanket impls are skipped; trait paths are fully qualified.
        for blanket in ["borrow", "into", "try_from", "type_id"] {
            assert!(
                by_name(blanket).is_none(),
                "{blanket} comes from a blanket impl"
            );
        }
        assert_eq!(
            by_name("clone").unwrap().via_trait.as_deref(),
            Some("core::clone::Clone")
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_reexport_path_resolves() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        // axum::Router is a re-export; should resolve and find the same methods.
        let canon = list_methods(&docs, &["axum", "routing", "Router"]).expect("canonical");
        let rexp = list_methods(&docs, &["axum", "Router"]).expect("re-export");
        assert_eq!(canon.len(), rexp.len());

        Ok(())
    }

    #[tokio::test]
    async fn test_unknown_type_returns_none() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let path = ["axum", "no_such_type"];
        assert!(matches!(
            list_methods(&docs, &path),
            Err(Error::ItemNotFound(_))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn traits_point_to_the_trait_tools() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let err = list_methods(&docs, &["axum", "handler", "Handler"]).unwrap_err();
        assert!(
            err.to_string()
                .contains("is a trait, not a type; get_item shows its methods"),
            "{err}"
        );
        Ok(())
    }
}
