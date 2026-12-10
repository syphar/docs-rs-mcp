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
