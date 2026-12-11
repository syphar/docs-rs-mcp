use std::{
    env,
    io::{self, IsTerminal as _},
    path::Path,
    process,
    time::Instant,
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
use tracing::{Instrument as _, error, info, info_span, level_filters::LevelFilter};
use tracing_appender::rolling;
use tracing_subscriber::{EnvFilter, Layer, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Loaded docs are millions of small allocations; mimalloc handles them
/// much faster than the system allocator.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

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

pub(crate) const APP_NAME: &str = env!("CARGO_PKG_NAME");
const ENV_NAME: &str = "DOCS_RS_MCP_LOG";

/// Initialize tracing with two sinks:
///   - stderr (compact, WARN+ by default) — for visibility during dev.
///     **Never** stdout: the MCP server speaks JSON-RPC over stdio, so any
///     stray byte to stdout corrupts the wire protocol.
///   - only with `log_dir` configured: one JSON file per day there, INFO+ by
///     default, shared by all server and CLI processes (each line is one
///     append). The `main` span tells processes apart.
///
/// Both honour `DOCS_RS_MCP_LOG` (an `EnvFilter`) if set.
fn init_tracing(config: &Config) -> Result<()> {
    let stderr_layer = fmt::layer()
        .compact()
        .with_writer(std::io::stderr)
        .with_filter(
            EnvFilter::builder()
                .with_env_var(ENV_NAME)
                .with_default_directive(LevelFilter::WARN.into())
                .from_env_lossy(),
        );

    let file_layer = if let Some(log_dir) = &config.log_dir {
        std::fs::create_dir_all(log_dir)?;
        let file_appender = rolling::Builder::new()
            .rotation(rolling::Rotation::DAILY)
            .filename_prefix(APP_NAME)
            .filename_suffix("log")
            .max_log_files(30)
            .build(log_dir)?;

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

    let config: Config = Figment::from(Serialized::defaults(Config::default()))
        .merge(Toml::file(&config_file))
        .extract()?;

    init_tracing(&config)?;

    let mode = if cli.command.is_some() { "cli" } else { "mcp" };
    run(cli.command, config, &config_file)
        .instrument(info_span!("main", pid = process::id(), mode))
        .await
}

async fn run(command: Option<Command>, config: Config, config_file: &Path) -> Result<()> {
    info!(
        cwd = env::current_dir()
            .map(|cwd| cwd.display().to_string())
            .ok(),
        mcp_version = env!("CARGO_PKG_VERSION"),
        config_file = %config_file.display(),
        ?config,
        "instance started"
    );

    let context = Context::new(config).await?;

    if let Some(command) = command {
        let started = Instant::now();
        let mut argv = env::args().skip(1);
        let tool = argv.next().unwrap_or_default().replace('-', "_");
        let arguments = serde_json::to_string(&argv.collect::<Vec<_>>())?;
        let result = command.run(&context).await;
        // The process ends right after this: freeing the loaded docs one by
        // one only costs time (a quarter of a warm aws-sdk-ec2 call).
        std::mem::forget(context);
        usage::log_tool_call("cli", &tool, &arguments, result.as_ref(), started.elapsed());
        match result {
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
