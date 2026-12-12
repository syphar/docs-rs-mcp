use crate::{
    client::get_docs::LoadedDocs,
    client::{
        get_item::find_item,
        items::{full_path, type_impls},
        render,
    },
    errors::Error,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Impl {
    /// Path of the trait being implemented (e.g. `"core::clone::Clone"`).
    pub(crate) trait_path: String,
    /// The impl header as Rust source, e.g. `impl<T> From<T> for T`.
    pub(crate) signature: String,
    /// Auto-derived by the compiler (typically auto-trait impls like `Send`,
    /// `Sync`, `Unpin`).
    pub(crate) is_synthetic: bool,
    /// This impl came from a blanket like `impl<T: Bound> Foo for T` rather
    /// than a direct `impl Foo for ThisType`.
    pub(crate) is_blanket: bool,
}

/// List the traits implemented by the type at `type_path`: a struct, enum,
/// union or primitive, the only kinds rustdoc records impls for directly.
pub(crate) fn list_impls(docs: &LoadedDocs, type_path: &[&str]) -> Result<Vec<Impl>, Error> {
    let (_id, item) = find_item(docs, type_path)?;
    let mut out: Vec<Impl> = type_impls(docs, item)
        .ok_or_else(|| Error::not_a_type(type_path, item))?
        .filter_map(|imp| {
            let trait_ = imp.trait_.as_ref()?;
            Some(Impl {
                trait_path: full_path(docs, trait_),
                signature: render::name_crate(docs, render::impl_header(imp)),
                is_synthetic: imp.is_synthetic,
                is_blanket: imp.blanket_impl.is_some(),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        a.trait_path
            .cmp(&b.trait_path)
            .then_with(|| a.is_blanket.cmp(&b.is_blanket))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::docs_fixture;
    use anyhow::Result;

    #[tokio::test]
    async fn test_router_impls() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let path = ["axum", "routing", "Router"];
        let impls = list_impls(&docs, &path).expect("Router exists");

        let trait_names: Vec<&str> = impls.iter().map(|i| i.trait_path.as_str()).collect();
        // Spot-checks against well-known impls. Use contains rather than full
        // pin because rustdoc's exact path strings can vary by edition.
        assert!(
            trait_names.iter().any(|p| p.ends_with("Clone")),
            "Router should implement Clone"
        );
        assert!(
            trait_names.iter().any(|p| p.ends_with("Debug")),
            "Router should implement Debug"
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_reexport_path_resolves() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let canon = list_impls(&docs, &["axum", "routing", "Router"]).expect("canonical");
        let rexp = list_impls(&docs, &["axum", "Router"]).expect("re-export");
        assert_eq!(canon.len(), rexp.len());

        Ok(())
    }

    #[tokio::test]
    async fn test_unknown_type_returns_none() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let path = ["axum", "no_such_type"];
        assert!(matches!(
            list_impls(&docs, &path),
            Err(Error::ItemNotFound(_))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn skips_impls_that_only_mention_the_type() -> Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;

        let impls = list_impls(&docs, &["axum", "extract", "ws", "Message"]).expect("Message");
        let signatures: Vec<&str> = impls.iter().map(|i| i.signature.as_str()).collect();

        assert!(signatures.contains(&"impl From<String> for Message"));
        assert!(!signatures.contains(&"impl From<Message> for Vec<u8>"));
        assert!(!signatures.contains(&"impl Sink<Message> for WebSocket"));
        Ok(())
    }
}
