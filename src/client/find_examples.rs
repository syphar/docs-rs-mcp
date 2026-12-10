use crate::{
    client::get_source::{fetch_source, parse_cargo_manifest},
    context::Context,
    errors::Error,
};
use anyhow::{Context as _, Result};
use serde::Serialize;
use std::path::Path;
use tokio::{fs, task::spawn_blocking};

#[derive(Debug, Serialize)]
pub(crate) struct Example {
    /// Cargo's idea of the example's name (what you'd pass to
    /// `cargo run --example <name>`).
    pub(crate) name: String,
    /// Absolute path of the example file on disk (in the server's extracted
    /// crate cache). The AI can read this directly with its own file tool.
    pub(crate) path: String,
    /// Features that must be enabled for this example to compile (from
    /// `required-features` in `Cargo.toml`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) required_features: Vec<String>,
    /// File contents. Included only when the caller asked for them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) content: Option<String>,
}

/// List examples for a crate: explicit `[[example]]` entries from
/// `Cargo.toml` plus auto-discovered `examples/*.rs` files, respecting
/// `autoexamples = false`. Empty when the crate ships no examples.
pub(crate) async fn find_examples(
    context: &Context,
    krate: &str,
    version: &semver::Version,
    include_content: bool,
) -> Result<Vec<Example>, Error> {
    let source_dir = fetch_source(context, krate, version).await?;
    examples_in(&source_dir, include_content).await
}

async fn examples_in(source_dir: &Path, include_content: bool) -> Result<Vec<Example>, Error> {
    let mut manifest = parse_cargo_manifest(source_dir).await?;
    // Older crates were published without explicit `[[example]]` entries;
    // cargo finds those on disk, and so does `complete_from_path`.
    let cargo_toml = source_dir.join("Cargo.toml");
    let manifest = spawn_blocking(move || {
        manifest
            .complete_from_path(&cargo_toml)
            .context("discovering crate targets")?;
        anyhow::Ok(manifest)
    })
    .await
    .map_err(anyhow::Error::from)??;

    let mut examples = Vec::new();
    for product in manifest.example {
        let Some(rel_path) = product.path else {
            continue;
        };
        let Some(name) = product.name else { continue };
        let abs_path = source_dir.join(&rel_path);
        let content = if include_content {
            Some(fs::read_to_string(&abs_path).await?)
        } else {
            None
        };
        examples.push(Example {
            name,
            path: abs_path.to_string_lossy().into_owned(),
            required_features: product.required_features,
            content,
        });
    }
    examples.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(examples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::test_env;

    #[tokio::test]
    async fn test_axum_examples() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 8, 9);
        let fixture = crate::test_utils::fixture("axum-0.8.9.crate")?;
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.crate")
            .with_status(200)
            .with_body_from_file(&fixture)
            .create();

        // The published `axum` crate doesn't ship its examples (those live in
        // the workspace at axum/examples/). So we expect None.
        assert!(
            find_examples(env.context(), "axum", &version, false)
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_itertools_examples() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 14, 0);
        let fixture = crate::test_utils::fixture("itertools-0.14.0.crate")?;
        let _mock = env
            .server
            .mock("GET", "/crates/itertools/itertools-0.14.0.crate")
            .with_status(200)
            .with_body_from_file(&fixture)
            .create();

        let examples = find_examples(env.context(), "itertools", &version, false).await?;

        assert_eq!(examples.len(), 1);
        let iris = &examples[0];
        assert_eq!(iris.name, "iris");
        assert!(iris.path.ends_with("/examples/iris.rs"));
        assert!(
            Path::new(&iris.path).is_absolute(),
            "path should be absolute so the AI can read it directly"
        );
        assert!(iris.content.is_none(), "content omitted by default");

        // With include_content=true, content is populated.
        let with_content = find_examples(env.context(), "itertools", &version, true).await?;
        assert!(with_content[0].content.is_some());

        Ok(())
    }

    #[tokio::test]
    async fn discovers_examples_not_listed_in_the_manifest() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"old\"\nversion = \"0.1.0\"\n",
        )?;
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::write(root.join("src/lib.rs"), "")?;
        std::fs::create_dir_all(root.join("examples"))?;
        std::fs::write(root.join("examples/demo.rs"), "fn main() {}")?;

        let examples = examples_in(root, true).await?;

        assert_eq!(examples.len(), 1);
        assert_eq!(examples[0].name, "demo");
        assert_eq!(examples[0].content.as_deref(), Some("fn main() {}"));
        Ok(())
    }
}
