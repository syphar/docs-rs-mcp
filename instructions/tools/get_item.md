Return one rustdoc item by fully-qualified canonical or re-export path. Use for a
specific item's signature, documentation, fields, variants, deprecation status, or
doctest examples—not for discovering an unknown path. Methods, associated items, and
variants use `Type::name` or `Trait::name`; on a type, inherent methods are found
before trait impl methods.

Returns target-resolution metadata and `{item: {kind, name, path, id, signature?, inner?,
deprecation, sealed?, span, attrs, docs?, examples?}}`; `signature` is Rust source:
function signatures, and declarations of structs, enums, traits, aliases, constants, macros, modules
with public fields, variants and trait members. Other kinds get `inner`, structured rustdoc data. `verbosity="signature"` omits docs and examples;
`verbosity="full"` includes them. `path` in the result is the shortest path the item can be imported by.
Paths into other crates are followed; the result then has `source_crate`, `source_version`, `source_path`.
Returns item-not-found or rustdoc-loading errors. Requires an exact version; use
`search_items` first when the path is uncertain.
