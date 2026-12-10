//! Helpers shared by the rustdoc JSON queries.

use rustdoc_types::{Id, Impl, ItemEnum, Type};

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

/// Canonical path of a referenced type or trait, or the path as written when
/// rustdoc doesn't know it.
pub(crate) fn full_path(docs: &rustdoc_types::Crate, path: &rustdoc_types::Path) -> String {
    path_of(docs, &path.id).unwrap_or_else(|| path.path.clone())
}

/// Impls of a struct, enum, union or primitive: `impl X for Type` and
/// `impl X for &Type`, including blanket impls rustdoc copied onto the type.
/// rustdoc's own list also has impls that only mention a struct, enum or
/// union, like `impl From<Type> for Vec<u8>`; those are skipped. `None` for
/// other items.
pub(crate) fn type_impls<'a>(
    docs: &'a rustdoc_types::Crate,
    item: &'a rustdoc_types::Item,
) -> Option<impl Iterator<Item = &'a Impl>> {
    let (ids, is_primitive) = match &item.inner {
        ItemEnum::Struct(s) => (&s.impls, false),
        ItemEnum::Enum(e) => (&e.impls, false),
        ItemEnum::Union(u) => (&u.impls, false),
        // Impls on primitives have `Type::Primitive`/`Slice`/... as `Self`.
        ItemEnum::Primitive(p) => (&p.impls, true),
        _ => return None,
    };
    Some(
        ids.iter()
            .filter_map(move |id| match &docs.index.get(id)?.inner {
                ItemEnum::Impl(imp) if is_primitive || is_type(&imp.for_, item.id) => Some(imp),
                _ => None,
            }),
    )
}

/// Whether `ty` is the type `id`, or a reference to it.
fn is_type(ty: &Type, id: Id) -> bool {
    match ty {
        Type::ResolvedPath(p) => p.id == id,
        Type::BorrowedRef { type_, .. } => is_type(type_, id),
        _ => false,
    }
}
