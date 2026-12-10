Find runnable Rust examples published under a crate release's `examples/` directory.
Prefer this for working examples; use `get_item` when doctests for a specific API item
are more relevant.

Returns `{examples: [{path, name, required_features, content?}]}`; `path` is inside the
crate. List the examples first, then pass `name` to get one example with its source.
`include_content=true` returns the source of all of them. An empty `examples` array means the crate published
no example files. Requires an exact version and returns an error when the release
archive cannot be fetched or parsed.
