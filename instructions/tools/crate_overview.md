Give a compact first-pass orientation to an unfamiliar crate at one exact version.
Prefer this for broad questions such as “what does this crate provide?” before drilling
into individual API items.

Returns target-resolution metadata, package metadata, default features, unconditional
direct runtime dependencies, public root modules, the other root items (`root_items`, at most 50; `root_items_truncated` when cut, call `list_module`), and up to 4,000 README characters
(`readme_truncated` is set when cut; call `readme` for all of it). The README may be absent. Follow with `search_items`, `list_module`, `get_item`, or
`list_methods` for API details. Rustdoc-unavailable and source-fetch failures are
reported as errors.
