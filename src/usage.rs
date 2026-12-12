//! One log line per tool call, so the logs show which tools agents use, with
//! which arguments, and how it went. Only written when `log_dir` is set.

use rmcp::{ErrorData as McpError, model::CallToolResult};
use std::time::Duration;
use tracing::info;

/// Log a finished tool call. `client` is the MCP client's name and version,
/// or `cli`; `arguments` is the call's arguments as JSON.
pub(crate) fn log_tool_call(
    client: &str,
    tool: &str,
    arguments: &str,
    result: Result<&CallToolResult, &McpError>,
    duration: Duration,
) {
    let outcome = result
        .ok()
        .and_then(|result| result.structured_content.as_ref())
        .map(Outcome::of)
        .unwrap_or_default();
    let (error, response_bytes) = match result {
        Ok(result) => {
            let text: Vec<&str> = result
                .content
                .iter()
                .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
                .collect();
            let failed = result.is_error == Some(true);
            (
                failed.then(|| text.concat()),
                text.iter().map(|t| t.len()).sum(),
            )
        }
        Err(err) => (Some(err.message.to_string()), 0),
    };
    info!(
        client,
        tool,
        arguments,
        error = error.as_deref(),
        response_bytes,
        source_crate = outcome.source_crate,
        target_fallback = outcome.target_fallback,
        truncated = outcome.truncated,
        did_you_mean = outcome.did_you_mean,
        duration_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        "tool call"
    );
}

/// How a call was answered, read from its result, to see which of the
/// complex parts agents actually reach.
#[derive(Debug, Default, PartialEq)]
struct Outcome<'a> {
    /// The answer came from another crate's docs (a re-export).
    source_crate: Option<&'a str>,
    /// The docs are for another target than the one asked for.
    target_fallback: bool,
    /// A list was cut off at `limit`.
    truncated: bool,
    /// Close names were suggested because nothing matched.
    did_you_mean: bool,
}

impl<'a> Outcome<'a> {
    fn of(result: &'a serde_json::Value) -> Self {
        let listed = |total: &str, list: &str| {
            let total = result.get(total).and_then(serde_json::Value::as_u64);
            let shown = result.get(list).and_then(serde_json::Value::as_array);
            matches!((total, shown), (Some(total), Some(shown)) if total > shown.len() as u64)
        };
        Self {
            source_crate: result.get("source_crate").and_then(|v| v.as_str()),
            target_fallback: result.get("target_fallback") == Some(&true.into()),
            truncated: listed("total_matches", "items")
                || listed("total_entries", "entries")
                || listed("total_methods", "methods"),
            did_you_mean: result
                .get("did_you_mean")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|names| !names.is_empty()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Outcome;
    use serde_json::json;

    #[test]
    fn outcome_reads_the_result() {
        let result = json!({
            "source_crate": "axum-core",
            "target_fallback": true,
            "items": [1, 2],
            "total_matches": 5,
            "did_you_mean": ["Mutex"],
        });
        assert_eq!(
            Outcome::of(&result),
            Outcome {
                source_crate: Some("axum-core"),
                target_fallback: true,
                truncated: true,
                did_you_mean: true,
            }
        );
        let complete = json!({"entries": [1], "total_entries": 1, "did_you_mean": []});
        assert_eq!(Outcome::of(&complete), Outcome::default());
    }
}
