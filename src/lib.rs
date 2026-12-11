//! docs-rs-mcp as a library: the binary's `main`, plus `run_command` for
//! integration tests.

mod app;
mod cli;
mod client;
mod context;
mod errors;
mod server;
#[cfg(test)]
mod test_utils;
mod tools;
mod types;
mod usage;

pub use app::main;
pub use context::{Config, Context};

use clap::Parser as _;
use rmcp::model::CallToolResult;

pub(crate) const APP_NAME: &str = env!("CARGO_PKG_NAME");

/// Run one CLI subcommand (`["get-item", "axum", "0.8.9", "axum::Router"]`)
/// as the binary does, returning the tool result or the error message.
pub async fn run_command(context: &Context, args: &[&str]) -> Result<CallToolResult, String> {
    let cli = cli::Cli::try_parse_from(std::iter::once(APP_NAME).chain(args.iter().copied()))
        .map_err(|err| err.to_string())?;
    match cli.command {
        None | Some(cli::Command::Skill { .. }) => Err("needs a tool subcommand".into()),
        Some(command) => command.run(context).await.map_err(|err| err.message.into()),
    }
}
