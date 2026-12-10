List direct public children of a crate module. Use to browse a crate one module at a
time or inspect re-exports; omit `path` for the crate root.

Returns target-resolution metadata, `{entries: [{name, kind, summary?, deprecated,
reexport?}]}`, and `unexpanded_external_globs`. Canonical module paths include the crate
name. Items behind `pub use other_crate::*` are not
listed: each `unexpanded_external_globs` entry names its `source_crate` and
`source_version`; list or search that crate to see them. Returns module-not-found or rustdoc-loading errors and requires an
exact version.
