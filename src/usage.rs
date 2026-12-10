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
        duration_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        "tool call"
    );
}
