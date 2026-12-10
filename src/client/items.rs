//! Helpers shared by the rustdoc JSON queries.

use rustdoc_types::ItemEnum;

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
