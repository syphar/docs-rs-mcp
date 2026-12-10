use crate::{
    APP_NAME,
    context::{Config, Context},
    tools::{
        changelog::{self, ChangelogArgs},
        crate_metadata::{self, CrateMetadataArgs},
        crate_overview::{self, CrateOverviewArgs},
        find_examples::{self, FindExamplesArgs},
        get_item::{self, GetItemArgs},
        inspect_feature_flags::{self, InspectFeatureFlagsArgs},
        list_implementors::{self, ListImplementorsArgs},
        list_impls::{self, ListImplsArgs},
        list_methods::{self, ListMethodsArgs},
        list_module::{self, ListModuleArgs},
        manifest_dependencies::{self, ManifestDependenciesArgs},
        readme::{self, ReadmeArgs},
        resolve_version::{self, ResolveVersionArgs},
        search_items::{self, SearchItemsArgs},
    },
};
use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};
use directories::BaseDirs;
use rmcp::{ErrorData as McpError, model::CallToolResult};
use std::path::PathBuf;

pub(crate) const SKILL: &str = include_str!("../skills/docs-rs-mcp/SKILL.md");

/// Without a subcommand, serves MCP over stdio. With one, runs that single
/// query, prints the JSON result to stdout and exits.
#[derive(Parser)]
#[command(name = APP_NAME, version, about)]
pub(crate) struct Cli {
    #[command(flatten)]
    pub(crate) config: Config,
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Resolve a semver requirement (or "latest") to a concrete version.
    #[command(long_about = include_str!("../instructions/tools/resolve_version.md"))]
    ResolveVersion(ResolveVersionArgs),
    /// Find items in a crate by name or kind.
    #[command(long_about = include_str!("../instructions/tools/search_items.md"))]
    SearchItems(SearchItemsArgs),
    /// List the contents of a module.
    #[command(long_about = include_str!("../instructions/tools/list_module.md"))]
    ListModule(ListModuleArgs),
    /// Show an item's signature, docs and examples.
    #[command(long_about = include_str!("../instructions/tools/get_item.md"))]
    GetItem(GetItemArgs),
    /// List the methods of a type.
    #[command(long_about = include_str!("../instructions/tools/list_methods.md"))]
    ListMethods(ListMethodsArgs),
    /// List the trait impls of a type.
    #[command(long_about = include_str!("../instructions/tools/list_impls.md"))]
    ListImpls(ListImplsArgs),
    /// List the implementors of a trait.
    #[command(long_about = include_str!("../instructions/tools/list_implementors.md"))]
    ListImplementors(ListImplementorsArgs),
    /// Show a crate's feature flags.
    #[command(long_about = include_str!("../instructions/tools/inspect_feature_flags.md"))]
    InspectFeatureFlags(InspectFeatureFlagsArgs),
    /// Show package metadata (description, license, MSRV, repository).
    #[command(long_about = include_str!("../instructions/tools/crate_metadata.md"))]
    CrateMetadata(CrateMetadataArgs),
    /// Orient yourself in a crate: metadata plus top-level items.
    #[command(long_about = include_str!("../instructions/tools/crate_overview.md"))]
    CrateOverview(CrateOverviewArgs),
    /// List the dependencies a crate's manifest declares.
    #[command(long_about = include_str!("../instructions/tools/manifest_dependencies.md"))]
    ManifestDependencies(ManifestDependenciesArgs),
    /// Show a crate's changelog, or one version's section of it.
    #[command(long_about = include_str!("../instructions/tools/changelog.md"))]
    Changelog(ChangelogArgs),
    /// List (and optionally show) a crate's examples.
    #[command(long_about = include_str!("../instructions/tools/find_examples.md"))]
    FindExamples(FindExamplesArgs),
    /// Show a crate's README.
    #[command(long_about = include_str!("../instructions/tools/readme.md"))]
    Readme(ReadmeArgs),
    /// Print the agent skill for this CLI, or install it.
    Skill {
        /// Write the skill to `<DIR>/docs-rs-mcp/SKILL.md` instead of printing
        /// it. DIR defaults to `~/.claude/skills`. Overwrites an existing file,
        /// so re-run after upgrading the binary.
        #[arg(long, value_name = "DIR")]
        install: Option<Option<PathBuf>>,
    },
}

impl Command {
    pub(crate) async fn run(self, context: &Context) -> Result<CallToolResult, McpError> {
        match self {
            Self::ResolveVersion(args) => resolve_version::handle(context, args).await,
            Self::SearchItems(args) => search_items::handle(context, args).await,
            Self::ListModule(args) => list_module::handle(context, args).await,
            Self::GetItem(args) => get_item::handle(context, args).await,
            Self::ListMethods(args) => list_methods::handle(context, args).await,
            Self::ListImpls(args) => list_impls::handle(context, args).await,
            Self::ListImplementors(args) => list_implementors::handle(context, args).await,
            Self::InspectFeatureFlags(args) => inspect_feature_flags::handle(context, args).await,
            Self::CrateMetadata(args) => crate_metadata::handle(context, args).await,
            Self::CrateOverview(args) => crate_overview::handle(context, args).await,
            Self::ManifestDependencies(args) => manifest_dependencies::handle(context, args).await,
            Self::Changelog(args) => changelog::handle(context, args).await,
            Self::FindExamples(args) => find_examples::handle(context, args).await,
            Self::Readme(args) => readme::handle(context, args).await,
            Self::Skill { .. } => unreachable!("handled before a context is built"),
        }
    }
}

/// Print the skill, or write it into `dir` (default `~/.claude/skills`).
pub(crate) fn skill(install: Option<Option<PathBuf>>) -> Result<()> {
    let Some(dir) = install else {
        print!("{SKILL}");
        return Ok(());
    };
    let dir = match dir {
        Some(dir) => dir,
        None => BaseDirs::new()
            .context("can't find base dirs")?
            .home_dir()
            .join(".claude/skills"),
    }
    .join(APP_NAME);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("SKILL.md");
    std::fs::write(&path, SKILL)?;
    eprintln!("installed skill to {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{client::get_item::Verbosity, server::DocsServer};
    use clap::CommandFactory as _;

    #[test]
    fn cli_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_tool_has_a_subcommand() {
        let cli = Cli::command();
        for tool in DocsServer::tool_router().list_all() {
            let name = tool.name.replace('_', "-");
            assert!(
                cli.find_subcommand(&name).is_some(),
                "tool {} has no `{name}` subcommand",
                tool.name
            );
        }
    }

    #[test]
    fn parses_like_the_mcp_tools() {
        let cli = Cli::try_parse_from([
            APP_NAME,
            "get-item",
            "axum",
            "0.8.4",
            "axum::Router",
            "--verbosity",
            "signature",
        ])
        .unwrap();
        let Some(Command::GetItem(args)) = cli.command else {
            panic!("expected get-item");
        };
        assert_eq!(args.krate, "axum");
        assert_eq!(args.version.to_string(), "0.8.4");
        assert_eq!(args.path, "axum::Router");
        assert_eq!(args.verbosity, Verbosity::Signature);
        assert_eq!(args.target, None);

        let cli = Cli::try_parse_from([APP_NAME, "resolve-version", "axum", "latest"]).unwrap();
        let Some(Command::ResolveVersion(args)) = cli.command else {
            panic!("expected resolve-version");
        };
        assert_eq!(args.req.as_ref(), &semver::VersionReq::STAR);

        assert!(
            Cli::try_parse_from([APP_NAME, "get-item", "axum", "^0.8", "axum::Router"]).is_err()
        );
    }

    #[test]
    fn installs_skill() {
        let dir = tempfile::tempdir().unwrap();
        skill(Some(Some(dir.path().to_owned()))).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(APP_NAME).join("SKILL.md")).unwrap(),
            SKILL
        );
    }
}
