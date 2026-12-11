Search one exact crate version's rustdoc items by name, path, or doc alias. Use
to discover structs, traits, functions, modules, or re-exports when the exact path is
unknown; use `get_item`, `list_methods`, or `list_module` to inspect a match.

Returns target-resolution metadata, `{items: [{id, name, path, kind, aliases,
deprecated?, reexport?}], total_matches}`, and `unexpanded_external_globs`. `items` holds at most
`limit` (default 20) of `total_matches`; raise `limit` or narrow `query`/`kind` when
more matched. Exact name matches come first; methods
and associated items have `Type::name` or `Trait::name` paths that `get_item` accepts. Paths are importable; the same item can
appear at several (same `id`). Items behind `pub use other_crate::*` are not
included: each `unexpanded_external_globs` entry names its `source_crate` and
`source_version`; search that crate to see them. Returns rustdoc-loading errors and
requires an exact version. Set `target` only when the project target differs from the
host. Items marked `#[doc(hidden)]` can appear and are not stable public API.
