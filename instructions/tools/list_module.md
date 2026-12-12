List direct public children of a crate module. Use to browse a crate one module at a
time or inspect re-exports; omit `path` for the crate root.

Returns target-resolution metadata, `{entries: [{name, kind, summary?, deprecated,
reexport?}], total_entries}`, and `unexpanded_external_globs`; `entries` holds at most
`limit` (default 200), so narrow with `search_items` when it's cut off. Canonical and re-export module paths are
accepted and include the crate name; a module re-exported from another crate is listed
from that crate, with `source_crate`, `source_version`, `source_path`. Items behind `pub use other_crate::*` are not
listed: each `unexpanded_external_globs` entry names its `source_crate` and
`source_version`; list or search that crate to see them. Returns module-not-found or rustdoc-loading errors and requires an
exact version.
