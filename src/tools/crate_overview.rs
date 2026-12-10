use crate::{
    client::{
        crate_metadata::{self, CrateMetadata},
        get_docs::TargetResolution,
        inspect_feature_flags::{self, Feature},
        list_module,
        manifest_dependencies::{self, Dependency, DependencyKind},
        readme,
    },
    context::Context,
    errors::Error,
    tools::{DocsArgs, render_response},
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};
use serde::Serialize;

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct CrateOverviewArgs {
    #[serde(flatten)]
    #[command(flatten)]
    pub(crate) docs: DocsArgs,
}

#[derive(Debug, Serialize)]
struct CrateOverviewResult {
    #[serde(flatten)]
    target: TargetResolution,
    metadata: CrateMetadata,
    default_features: Vec<Feature>,
    direct_dependencies: Vec<Dependency>,
    public_modules: Vec<list_module::Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    readme: Option<readme::Readme>,
    /// Set when `readme.content` was cut to [`README_CHARS`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    readme_truncated: bool,
}

const README_CHARS: usize = 4_000;

#[tracing::instrument(
    name = "tool.crate_overview",
    skip(context),
    fields(
        krate = %args.docs.krate,
        version = %args.docs.version.as_ref(),
        target = args.docs.target.as_deref(),
    ),
)]
pub(crate) async fn handle(
    context: &Context,
    args: CrateOverviewArgs,
) -> Result<CallToolResult, McpError> {
    let (docs, metadata, features, dependencies) = tokio::try_join!(
        args.docs.load(context),
        crate_metadata::crate_metadata(context, &args.docs.krate, args.docs.version.as_ref()),
        inspect_feature_flags::inspect_feature_flags(
            context,
            &args.docs.krate,
            args.docs.version.as_ref()
        ),
        manifest_dependencies::manifest_dependencies(
            context,
            &args.docs.krate,
            args.docs.version.as_ref()
        ),
    )?;
    let mut readme_truncated = false;
    let readme = match readme::readme(context, &args.docs.krate, args.docs.version.as_ref()).await {
        Ok(mut readme) => {
            if let Some((cut, _)) = readme.content.char_indices().nth(README_CHARS) {
                readme.content.truncate(cut);
                readme_truncated = true;
            }
            Some(readme)
        }
        Err(Error::MissingSourceFile(_)) => None,
        Err(error) => return Err(error.into()),
    };
    let listing = list_module::list_module(&docs, None)?;

    render_response(CrateOverviewResult {
        target: docs.target_resolution(),
        metadata,
        default_features: features
            .into_iter()
            .filter(|feature| feature.default || feature.name == "default")
            .collect(),
        direct_dependencies: dependencies
            .into_iter()
            .filter(|dependency| {
                dependency.kind == DependencyKind::Normal && dependency.target.is_none()
            })
            .collect(),
        public_modules: listing
            .entries
            .into_iter()
            .filter(|entry| entry.kind == crate::types::rustdoc_types::ItemKind::Module)
            .collect(),
        readme,
        readme_truncated,
    })
}
