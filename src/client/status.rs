use crate::{client::CLIENT, context::Context, errors::Error};
use anyhow::Context as _;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub(crate) struct Status {
    pub(crate) doc_status: bool,
    pub(crate) version: semver::Version,
}

/// docs.rs redirects `*` and `=1.2.3` to `latest` and `1.2.3`, which costs a
/// second round trip (~200ms); ask for those directly.
fn url_segment(req: &semver::VersionReq) -> String {
    let req = req.to_string();
    if req == "*" {
        return "latest".into();
    }
    match req.strip_prefix('=') {
        Some(version) if semver::Version::parse(version).is_ok() => version.into(),
        _ => req,
    }
}

pub(crate) async fn get_docs_status(
    context: &Context,
    krate: &str,
    req_version: impl Into<&semver::VersionReq>,
) -> Result<Status, Error> {
    let req_version = req_version.into();
    let segment = url_segment(req_version);
    let url = context
        .docs_rs_server
        .join(&format!("/crate/{krate}/{segment}/status.json"))
        .context("can't build status url")?;

    let response = CLIENT.get(url.clone()).send().await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(Error::NoMatchingVersion {
            krate: krate.to_string(),
            req: req_version.to_string(),
        });
    }

    Ok(response.error_for_status()?.json().await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::test_env;
    use anyhow::Result;

    #[tokio::test]
    async fn test_success() -> Result<()> {
        let mut env = test_env().await?;

        let version = semver::Version::new(1, 2, 3);
        let status = Status {
            doc_status: true,
            version,
        };

        let _mock = env
            .server
            .mock("GET", "/crate/itertools/%5E1.2.3/status.json")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&status)?)
            .create();

        assert_eq!(
            get_docs_status(
                env.context(),
                "itertools",
                &semver::VersionReq::parse("1.2.3").unwrap(),
            )
            .await?,
            status
        );

        Ok(())
    }

    #[test]
    fn skips_docs_rs_redirects() {
        let segment = |req: &str| url_segment(&semver::VersionReq::parse(req).unwrap());
        assert_eq!(segment("*"), "latest");
        assert_eq!(segment("=1.2.3"), "1.2.3");
        assert_eq!(segment("=1.2.3-beta.1"), "1.2.3-beta.1");
        assert_eq!(segment("^1.2"), "^1.2");
        assert_eq!(segment("=1.2"), "=1.2");
    }

    #[tokio::test]
    async fn test_not_found() -> Result<()> {
        let mut env = test_env().await?;

        let _mock = env
            .server
            .mock("GET", "/crate/itertools/%5E1.2.3/status.json")
            .with_status(404)
            .create();

        assert!(matches!(
            get_docs_status(
                env.context(),
                "itertools",
                &semver::VersionReq::parse("1.2.3").unwrap(),
            )
            .await,
            Err(Error::NoMatchingVersion { .. })
        ));

        Ok(())
    }
}
