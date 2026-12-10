use crate::{
    client::{
        crate_metadata::local,
        get_source::{Source, fetch_source},
    },
    context::Context,
    errors::Error,
};
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Readme {
    /// Path of the README file inside the crate source, e.g. `README.md`.
    pub(crate) source_file: String,
    /// README contents, decoded as UTF-8 with replacement for invalid bytes.
    pub(crate) content: String,
}

const DEFAULT_README_CANDIDATES: &[&str] = &["README.md", "README.txt", "README"];

/// Path and contents of the README: the one `package.readme` names, or the
/// first default name that exists.
fn read_readme(source: &mut Source) -> Result<(String, Vec<u8>), Error> {
    let manifest = source.manifest()?;
    let named = manifest.package.as_ref().and_then(|pkg| local(&pkg.readme));
    match named {
        Some(cargo_manifest::StringOrBool::String(path)) => {
            let content = source
                .read(&path)?
                .ok_or_else(|| Error::MissingSourceFile(path.clone()))?;
            Ok((path, content))
        }
        Some(cargo_manifest::StringOrBool::Bool(false)) => Err(Error::MissingSourceFile(
            "readme disabled in crate".to_string(),
        )),
        Some(cargo_manifest::StringOrBool::Bool(true)) | None => source
            .read_first(DEFAULT_README_CANDIDATES)
            .map(|(path, content)| (path.to_string(), content)),
    }
}

pub(crate) async fn readme(
    context: &Context,
    krate: &str,
    version: &semver::Version,
) -> Result<Readme, Error> {
    let mut source = fetch_source(context, krate, version).await?;
    let (path, bytes) = read_readme(&mut source)?;

    Ok(Readme {
        content: String::from_utf8_lossy(&bytes).into_owned(),
        source_file: path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::test_env;

    #[tokio::test]
    async fn test_axum_readme() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 8, 9);
        let fixture = crate::test_utils::fixture("axum-0.8.9.zip")?;
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.zip")
            .with_status(200)
            .with_body_from_file(&fixture)
            .create();

        let readme = readme(env.context(), "axum", &version).await?;

        assert!(readme.source_file.ends_with("README.md"));
        assert!(readme.content.contains("axum"));
        Ok(())
    }
}
