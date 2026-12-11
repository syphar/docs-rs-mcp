List public trait implementations recorded for a struct, enum, union, or primitive.
Use for “which traits does this type implement?” or Send/Sync questions; use
`list_methods` for callable methods. Only impls in the type's own crate are listed; for
a trait from another crate ("does `Bytes` implement `IntoResponse`?"), use
`list_implementors` on that trait, in its crate.

Returns target-resolution metadata and `{impls: [{trait_path, signature, is_synthetic,
is_blanket}]}`, including compiler-generated auto traits and applicable blanket impls.
`signature` is the impl header as Rust source; negative impls show as `impl !Send for ..`.
Canonical and re-export type paths are accepted. Returns type-not-found,
unsupported-item-kind, or rustdoc-loading errors and requires an exact version. Paths into other crates (`pub use bytes::Bytes`) are followed; results from there carry `source_crate`, `source_version` and `source_path`.
