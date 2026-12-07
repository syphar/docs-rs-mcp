Resolve a crate name and semver requirement to one concrete published version. Always
call this before other tools unless you already have a fully specified version such as
`1.2.3`. Use for latest-version, compatibility-range, publication, or docs.rs build
status questions.

`req` accepts Cargo semver requirements plus `latest` and `newest`; a bare complete
version is treated as exact. Returns `{version, doc_status}` where `doc_status=true`
means docs.rs built docs for that version; rustdoc-backed tools can still fail when the
build's rustdoc JSON is missing or in an unsupported format. Returns an error when no
published release matches or docs.rs cannot be reached.
