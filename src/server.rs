use crate::{
    context::Context,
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
    usage,
};
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext, wrapper::Parameters},
    model::*,
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use std::time::Instant;

pub struct DocsServer {
    tool_router: ToolRouter<DocsServer>,
    config: Context,
}

#[tool_router(vis = "pub(crate)")]
impl DocsServer {
    pub fn new(config: Context) -> Self {
        Self {
            tool_router: Self::tool_router(),
            config,
        }
    }

    #[doc = include_str!("../instructions/tools/resolve_version.md")]
    #[tool]
    async fn resolve_version(
        &self,
        Parameters(args): Parameters<ResolveVersionArgs>,
    ) -> Result<CallToolResult, McpError> {
        resolve_version::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/search_items.md")]
    #[tool]
    async fn search_items(
        &self,
        Parameters(args): Parameters<SearchItemsArgs>,
    ) -> Result<CallToolResult, McpError> {
        search_items::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/list_module.md")]
    #[tool]
    async fn list_module(
        &self,
        Parameters(args): Parameters<ListModuleArgs>,
    ) -> Result<CallToolResult, McpError> {
        list_module::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/get_item.md")]
    #[tool]
    async fn get_item(
        &self,
        Parameters(args): Parameters<GetItemArgs>,
    ) -> Result<CallToolResult, McpError> {
        get_item::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/list_methods.md")]
    #[tool]
    async fn list_methods(
        &self,
        Parameters(args): Parameters<ListMethodsArgs>,
    ) -> Result<CallToolResult, McpError> {
        list_methods::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/list_impls.md")]
    #[tool]
    async fn list_impls(
        &self,
        Parameters(args): Parameters<ListImplsArgs>,
    ) -> Result<CallToolResult, McpError> {
        list_impls::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/list_implementors.md")]
    #[tool]
    async fn list_implementors(
        &self,
        Parameters(args): Parameters<ListImplementorsArgs>,
    ) -> Result<CallToolResult, McpError> {
        list_implementors::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/inspect_feature_flags.md")]
    #[tool]
    async fn inspect_feature_flags(
        &self,
        Parameters(args): Parameters<InspectFeatureFlagsArgs>,
    ) -> Result<CallToolResult, McpError> {
        inspect_feature_flags::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/crate_metadata.md")]
    #[tool]
    async fn crate_metadata(
        &self,
        Parameters(args): Parameters<CrateMetadataArgs>,
    ) -> Result<CallToolResult, McpError> {
        crate_metadata::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/crate_overview.md")]
    #[tool]
    async fn crate_overview(
        &self,
        Parameters(args): Parameters<CrateOverviewArgs>,
    ) -> Result<CallToolResult, McpError> {
        crate_overview::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/manifest_dependencies.md")]
    #[tool]
    async fn manifest_dependencies(
        &self,
        Parameters(args): Parameters<ManifestDependenciesArgs>,
    ) -> Result<CallToolResult, McpError> {
        manifest_dependencies::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/changelog.md")]
    #[tool]
    async fn changelog(
        &self,
        Parameters(args): Parameters<ChangelogArgs>,
    ) -> Result<CallToolResult, McpError> {
        changelog::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/find_examples.md")]
    #[tool]
    async fn find_examples(
        &self,
        Parameters(args): Parameters<FindExamplesArgs>,
    ) -> Result<CallToolResult, McpError> {
        find_examples::handle(&self.config, args).await
    }

    #[doc = include_str!("../instructions/tools/readme.md")]
    #[tool]
    async fn readme(
        &self,
        Parameters(args): Parameters<ReadmeArgs>,
    ) -> Result<CallToolResult, McpError> {
        readme::handle(&self.config, args).await
    }
}

#[tool_handler]
impl ServerHandler for DocsServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(include_str!("../instructions/server.md").to_string())
    }

    /// Return failures of known tools as tool results (`isError: true`)
    /// instead of JSON-RPC errors: clients usually hide protocol errors from
    /// the model, so it couldn't see why a call failed. Unknown tools stay
    /// protocol errors.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let started = Instant::now();
        let known = self.tool_router.get(&request.name).is_some();
        let name = request.name.clone();
        let arguments = serde_json::to_string(&request.arguments.clone().unwrap_or_default())
            .unwrap_or_default();
        let client = context
            .peer
            .peer_info()
            .map(|info| format!("{} {}", info.client_info.name, info.client_info.version))
            .unwrap_or_default();

        let response = match self
            .tool_router
            .call(ToolCallContext::new(self, request, context))
            .await
        {
            Err(err) if known => {
                Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]).into())
            }
            other => other,
        };

        match &response {
            Ok(CallToolResponse::Complete(result)) => {
                usage::log_tool_call(&client, &name, &arguments, Ok(result), started.elapsed());
            }
            Err(err) => {
                usage::log_tool_call(&client, &name, &arguments, Err(err), started.elapsed());
            }
            // Our tools always complete.
            Ok(_) => {}
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::test_env;
    use rmcp::ServiceExt as _;
    use std::fs;

    #[tokio::test]
    async fn tool_failures_are_tool_results_and_unknown_tools_are_protocol_errors()
    -> anyhow::Result<()> {
        let mut env = test_env().await?;
        let _mock = env
            .server
            .mock("GET", "/crate/missing/latest/status.json")
            .with_status(404)
            .create();
        let mut context = Context::new(env.context().config().clone()).await?;
        context.docs_rs_server = env.context().docs_rs_server.clone();

        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(async move {
            DocsServer::new(context)
                .serve(server_io)
                .await?
                .waiting()
                .await?;
            anyhow::Ok(())
        });
        let client = ().serve(client_io).await?;

        let args = serde_json::json!({ "krate": "missing", "req": "*" });
        let result = client
            .call_tool(
                CallToolRequestParams::new("resolve_version")
                    .with_arguments(args.as_object().unwrap().clone()),
            )
            .await?;
        assert_eq!(result.is_error, Some(true));
        let text = result.content[0].as_text().unwrap().text.clone();
        assert!(text.contains("no version of missing matching *"), "{text}");

        assert!(
            client
                .call_tool(CallToolRequestParams::new("no_such_tool"))
                .await
                .is_err()
        );

        client.cancel().await?;
        server.await??;
        Ok(())
    }

    #[test]
    fn tool_descriptions_match_instruction_files() {
        for tool in DocsServer::tool_router().list_all() {
            let markdown_file = format!("./instructions/tools/{}.md", tool.name);

            assert_eq!(
                tool.description.unwrap(),
                fs::read_to_string(markdown_file).unwrap()
            );
        }
    }

    #[test]
    fn instructions_are_concise_for_tool_discovery() {
        const MAX_SERVER_WORDS: usize = 150;
        const MAX_TOOL_WORDS: usize = 150;

        let server_instructions = include_str!("../instructions/server.md");
        assert!(
            server_instructions.split_whitespace().count() <= MAX_SERVER_WORDS,
            "server instructions exceed {MAX_SERVER_WORDS} words"
        );

        for tool in DocsServer::tool_router().list_all() {
            let description = tool.description.unwrap();
            let words = description.split_whitespace().count();
            assert!(
                words <= MAX_TOOL_WORDS,
                "tool {} description has {words} words; maximum is {MAX_TOOL_WORDS}",
                tool.name
            );
            assert!(
                description.contains("Return") || description.contains("Returns"),
                "tool {} description does not state its return contract",
                tool.name
            );
        }
    }
}
