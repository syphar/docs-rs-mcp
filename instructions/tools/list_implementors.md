List types that implement a public trait within one crate's rustdoc JSON. Use for “what
implements this trait?”; use `list_impls` for the inverse question about one type.

Returns target-resolution metadata and `{sealed?, implementors: [{type_path?, signature}]}`.
`sealed: true` means other crates can't implement the trait.
`signature` is the impl header as Rust source; `type_path` is omitted for unnamed types
such as references, tuples, and blanket impls. Results cannot include implementations defined only in downstream or
unrelated crates. Returns trait-not-found or rustdoc-loading errors and requires an
exact version. Paths into other crates (`pub use bytes::Bytes`) are followed; results from there carry `source_crate`, `source_version` and `source_path`.
