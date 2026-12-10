use std::{
    env,
    io::{self, IsTerminal as _},
    process,
};

use crate::{
    cli::{Cli, Command},
    context::{Config, Context},
    server::DocsServer,
};
use anyhow::{Context as _, Result};
use clap::Parser as _;
use directories::BaseDirs;
use figment::{
    Figment,
    providers::{Format as _, Serialized, Toml},
};
use rmcp::{ServiceExt, transport::stdio};
use tokio::fs;
use tracing::{error, info, level_filters::LevelFilter};
use tracing_appender::rolling;
use tracing_subscriber::{EnvFilter, Layer, fmt, layer::SubscriberExt, util::SubscriberInitExt};

mod cli;
mod client;
mod context;
mod errors;
mod server;
#[cfg(test)]
mod test_utils;
mod tools;
mod types;

pub(crate) const APP_NAME: &str = env!("CARGO_PKG_NAME");
const ENV_NAME: &str = "DOCS_RS_MCP_LOG";

/// Initialize tracing with two sinks:
///   - stderr (compact, WARN+ by default) — for visibility during dev.
///     **Never** stdout: the MCP server speaks JSON-RPC over stdio, so any
///     stray byte to stdout corrupts the wire protocol.
///   - daily-rolled file under `<cache>/logs/`, JSON, INFO+ by default —
///     persistent record for later inspection. The PID is part of the
///     filename so concurrent instances don't share a file. Each event is
///     flushed to disk immediately (see `FlushOnWrite`) so we survive
///     SIGKILL with the log intact.
///
/// All layers honour `RUST_LOG` if set.
///
/// `log_to_file` is off in CLI mode: the per-PID file name would leave one
/// file per invocation, which `max_log_files` never prunes.
fn init_tracing(config: &Config, log_to_file: bool) -> Result<()> {
    let pid = process::id();

    let stderr_layer = fmt::layer()
        .compact()
        .with_writer(std::io::stderr)
        .with_filter(
            EnvFilter::builder()
                .with_env_var(ENV_NAME)
                .with_default_directive(LevelFilter::WARN.into())
                .from_env_lossy(),
        );

    let file_layer = if log_to_file {
        let file_appender = rolling::Builder::new()
            .rotation(rolling::Rotation::DAILY)
            .filename_prefix(format!("{APP_NAME}.{pid}"))
            .filename_suffix("log")
            .max_log_files(10)
            .build(&config.log_dir)?;

        Some(
            fmt::layer()
                .json()
                .with_ansi(false)
                .with_writer(file_appender)
                .with_filter(
                    EnvFilter::builder()
                        .with_env_var(ENV_NAME)
                        .with_default_directive(LevelFilter::INFO.into())
                        .from_env_lossy(),
                ),
        )
    } else {
        None
    };

    tracing_subscriber::registry()
        .with(stderr_layer)
        .with(file_layer)
        .init();

    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let config_file = BaseDirs::new()
        .context("can't find base dirs")?
        .config_dir()
        .join(APP_NAME)
        .join("config.toml");

    fs::create_dir_all(&config_file.parent().unwrap()).await?;

    let cli = Cli::parse();

    if let Some(Command::Skill { install }) = cli.command {
        return cli::skill(install);
    }

    let config: Config = Figment::new()
        .merge(Serialized::defaults(cli.config))
        .merge(Toml::file(&config_file))
        .extract()?;

    init_tracing(&config, cli.command.is_none())?;

    info!(
        cwd = env::current_dir()
            .map(|cwd| cwd.display().to_string())
            .ok(),
        mcp_version = env!("CARGO_PKG_VERSION"),
        config_file = %config_file.display(),
        ?config,
        "instance started"
    );

    info!(log_dir = %config.log_dir.display(), "tracing initialized");

    let context = Context::new(config).await?;

    if let Some(command) = cli.command {
        match command.run(&context).await {
            Ok(result) => {
                // Pretty JSON for humans in a terminal. Piped (as agents run it),
                // print the text content blocks, i.e. what an MCP client shows the model.
                if io::stdout().is_terminal()
                    && let Some(value) = &result.structured_content
                {
                    println!("{}", serde_json::to_string_pretty(value)?);
                    return Ok(());
                }
                for block in &result.content {
                    if let Some(text) = block.as_text() {
                        println!("{}", text.text);
                    }
                }
                return Ok(());
            }
            Err(err) => {
                eprintln!("error: {}", err.message);
                process::exit(1);
            }
        }
    }

    let service = DocsServer::new(context)
        .serve(stdio())
        .await
        .inspect_err(|e| {
            error!(?e, "serving error");
        })?;

    service.waiting().await?;
    Ok(())
}
