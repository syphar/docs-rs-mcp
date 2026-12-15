use crate::types::names::CrateName;
use crate::{
    client::status::get_docs_status, context::Context, errors::Error, tools::render_response,
    types::semver::VersionReq,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, schemars};

#[derive(Debug, clap::Args, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ResolveVersionArgs {
    /// Name of the crate on crates.io / docs.rs.
    #[serde(alias = "name", alias = "crate")]
    #[arg(value_name = "CRATE")]
    pub(crate) krate: CrateName,
    /// Semver requirement. A fully-qualified bare version such as "1.2.3"
    /// is treated as an exact match. Partial versions and explicit
    /// requirements use Cargo semantics. Examples: "1.2", "^1.5", "~1.2",
    /// ">=1.2, <1.5", "*". Defaults to "*" (latest).
    #[serde(default)]
    #[arg(default_value = "*", value_parser = crate::types::parse_via_serde::<VersionReq>)]
    pub(crate) req: VersionReq,
}

#[tracing::instrument(
    name = "tool.resolve_version",
    skip(context),
    fields(krate = %args.krate, req = %args.req.as_ref()),
)]
pub(crate) async fn handle(
    context: &Context,
    args: ResolveVersionArgs,
) -> Result<CallToolResult, McpError> {
    // Errors, including "not found", aren't cached.
    let status = context
        .resolver_cache
        .entry((args.krate.to_string(), args.req.clone().into()))
        .or_try_insert_with(get_docs_status(context, &args.krate, args.req.as_ref()))
        .await
        .map_err(Error::from)?
        .into_value();

    render_response(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{client::status::Status, test_utils::test_env};
    use anyhow::Result;

    #[tokio::test]
    async fn resolver_cache_is_scoped_by_crate_name() -> Result<()> {
        let mut env = test_env().await?;
        let axum = Status {
            doc_status: true,
            version: semver::Version::new(0, 8, 9),
        };
        let tokio = Status {
            doc_status: true,
            version: semver::Version::new(1, 45, 1),
        };

        let _axum_mock = env
            .server
            .mock("GET", "/crate/axum/latest/status.json")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&axum)?)
            .create();
        let _tokio_mock = env
            .server
            .mock("GET", "/crate/tokio/latest/status.json")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&tokio)?)
            .create();

        let axum_result = handle(
            env.context(),
            ResolveVersionArgs {
                krate: "axum".parse().unwrap(),
                req: VersionReq::default(),
            },
        )
        .await?;
        let tokio_result = handle(
            env.context(),
            ResolveVersionArgs {
                krate: "tokio".parse().unwrap(),
                req: VersionReq::default(),
            },
        )
        .await?;

        assert_eq!(
            axum_result.structured_content,
            Some(serde_json::to_value(axum)?)
        );
        assert_eq!(
            tokio_result.structured_content,
            Some(serde_json::to_value(tokio)?)
        );
        Ok(())
    }

    #[tokio::test]
    async fn not_found_is_not_cached() -> Result<()> {
        let mut env = test_env().await?;
        let mock = env
            .server
            .mock("GET", "/crate/missing/latest/status.json")
            .with_status(404)
            .expect(2)
            .create();

        for _ in 0..2 {
            let args = ResolveVersionArgs {
                krate: "missing".parse().unwrap(),
                req: VersionReq::default(),
            };
            assert!(handle(env.context(), args).await.is_err());
        }

        mock.assert();
        Ok(())
    }
}
