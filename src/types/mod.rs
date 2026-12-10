pub(crate) mod crates_io_validation;
pub(crate) mod names;
pub(crate) mod rustdoc_types;
pub(crate) mod semver;

/// clap value parser that reuses a type's serde `Deserialize` from a JSON
/// string, so CLI arguments follow the same rules as MCP tool arguments.
pub(crate) fn parse_via_serde<T: serde::de::DeserializeOwned>(
    value: &str,
) -> Result<T, serde_json::Error> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
}
