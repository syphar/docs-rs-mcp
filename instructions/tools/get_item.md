Return one rustdoc item by fully-qualified canonical or re-export path. Use for a
specific item's signature, documentation, fields, variants, deprecation status, or
doctest examples—not for discovering an unknown path. Methods, associated items, and
variants use `Type::name` or `Trait::name`; on a type, inherent methods are found
before trait impl methods.

Returns target-resolution metadata and `{item: {kind, name, path, id, signature?, inner?,
deprecation, sealed?, span, attrs, docs?, examples?}}`; functions get `signature` as Rust source,
other kinds get `inner`, structured rustdoc data whose shape depends on item kind. `verbosity="signature"` omits docs and examples;
`verbosity="full"` includes them. `path` in the result is the shortest path the item can be imported by.
Returns item-not-found (naming the source crate for re-exports from other crates) or rustdoc-loading errors. Requires an exact version; use
`search_items` first when the path is uncertain.
