use crate::{
    client::{get_source::fetch_source, items::closest},
    context::Context,
    errors::Error,
};
use anyhow::{Context as _, Result};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Example {
    /// Cargo's idea of the example's name (what you'd pass to
    /// `cargo run --example <name>`).
    pub(crate) name: String,
    /// Path of the example's main file inside the crate, e.g.
    /// `examples/demo.rs`.
    pub(crate) path: String,
    /// Features that must be enabled for this example to compile (from
    /// `required-features` in `Cargo.toml`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) required_features: Vec<String>,
    /// Source of the main file. Included only when the caller asked for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) content: Option<String>,
}

/// List examples for a crate: explicit `[[example]]` entries from
/// `Cargo.toml` plus auto-discovered `examples/*.rs` files, respecting
/// `autoexamples = false`. Empty when the crate ships no examples. With
/// `name`, only that example, with its content.
pub(crate) async fn find_examples(
    context: &Context,
    krate: &str,
    version: &semver::Version,
    name: Option<&str>,
    include_content: bool,
) -> Result<Vec<Example>, Error> {
    let mut source = fetch_source(context, krate, version).await?;
    let mut manifest = source.manifest()?;
    // Older crates were published without explicit `[[example]]` entries;
    // cargo finds those in `examples/`, and so does completing the manifest.
    manifest
        .complete_from_abstract_filesystem(&source)
        .context("discovering crate targets")?;

    let all_names: Vec<String> = manifest
        .example
        .iter()
        .filter_map(|product| product.name.clone())
        .collect();
    let mut examples = Vec::new();
    for product in manifest.example {
        let (Some(example_name), Some(path)) = (product.name, product.path) else {
            continue;
        };
        if name.is_some_and(|name| name != example_name) {
            continue;
        }
        let path = path.trim_start_matches("./").to_string();
        let content = if include_content || name.is_some() {
            let bytes = source
                .read(&path)?
                .ok_or_else(|| Error::MissingSourceFile(path.clone()))?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        } else {
            None
        };
        examples.push(Example {
            name: example_name,
            path,
            required_features: product.required_features,
            content,
        });
    }
    if let Some(name) = name
        && examples.is_empty()
    {
        return Err(Error::ExampleNotFound {
            name: name.to_string(),
            closest: closest(name, all_names.iter().map(String::as_str)),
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
        let fixture = crate::test_utils::fixture("axum-0.8.9.zip")?;
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.zip")
            .with_status(200)
            .with_body_from_file(&fixture)
            .create();

        // The published `axum` crate doesn't ship its examples (those live in
        // the workspace at axum/examples/). So we expect None.
        assert!(
            find_examples(env.context(), "axum", &version, None, false)
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_itertools_examples() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 14, 0);
        let fixture = crate::test_utils::fixture("itertools-0.14.0.zip")?;
        let _mock = env
            .server
            .mock("GET", "/crates/itertools/itertools-0.14.0.zip")
            .with_status(200)
            .with_body_from_file(&fixture)
            .create();

        let examples = find_examples(env.context(), "itertools", &version, None, false).await?;

        assert_eq!(examples.len(), 1);
        let iris = &examples[0];
        assert_eq!(iris.name, "iris");
        assert_eq!(iris.path, "examples/iris.rs");
        assert!(iris.content.is_none(), "content omitted by default");

        // With include_content=true, content is populated.
        let with_content = find_examples(env.context(), "itertools", &version, None, true).await?;
        assert!(with_content[0].content.is_some());

        Ok(())
    }

    #[tokio::test]
    async fn discovers_examples_not_listed_in_the_manifest() -> Result<()> {
        use std::io::Write as _;
        use zip::{ZipWriter, write::SimpleFileOptions};

        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, content) in [
            (
                "Cargo.toml",
                "[package]\nname = \"old\"\nversion = \"0.1.0\"\n",
            ),
            ("src/lib.rs", ""),
            ("examples/demo.rs", "mod util;\nfn main() {}"),
            ("examples/util.rs", "pub fn help() {}"),
        ] {
            zip.start_file(name, options)?;
            zip.write_all(content.as_bytes())?;
        }
        let body = zip.finish()?.into_inner();

        let mut env = test_env().await?;
        let _mock = env
            .server
            .mock("GET", "/crates/old/old-0.1.0.zip")
            .with_body(body)
            .create();

        let version = semver::Version::new(0, 1, 0);
        let examples = find_examples(env.context(), "old", &version, None, false).await?;
        let names: Vec<&str> = examples.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["demo", "util"]);

        // A name picks one example and includes its content.
        let demo = find_examples(env.context(), "old", &version, Some("demo"), false).await?;
        assert_eq!(demo.len(), 1);
        assert_eq!(demo[0].path, "examples/demo.rs");
        assert_eq!(demo[0].content.as_deref(), Some("mod util;\nfn main() {}"));

        let missing = find_examples(env.context(), "old", &version, Some("nope"), false).await;
        assert!(matches!(missing, Err(Error::ExampleNotFound { .. })));
        // A near miss names the example.
        let typo = find_examples(env.context(), "old", &version, Some("dmeo"), false).await;
        assert_eq!(
            typo.unwrap_err().to_string(),
            "example `dmeo` not found; closest: demo"
        );
        Ok(())
    }
}
