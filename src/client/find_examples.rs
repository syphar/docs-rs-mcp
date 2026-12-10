use crate::{
    client::get_source::{Source, fetch_source},
    context::Context,
    errors::Error,
};
use anyhow::{Context as _, Result};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tokio::task::spawn_blocking;

#[derive(Debug, Serialize)]
pub(crate) struct Example {
    /// Cargo's idea of the example's name (what you'd pass to
    /// `cargo run --example <name>`).
    pub(crate) name: String,
    /// Absolute path of the example file on disk, unpacked into the server's
    /// cache. The AI can read this directly with its own file tool.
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
/// `autoexamples = false`. Empty when the crate ships no examples. Each
/// example's directory is unpacked into the cache so its path can be read.
pub(crate) async fn find_examples(
    context: &Context,
    krate: &str,
    version: &semver::Version,
    include_content: bool,
) -> Result<Vec<Example>, Error> {
    let source = fetch_source(context, krate, version).await?;
    // Discovery and unpacking do blocking file I/O.
    spawn_blocking(move || examples_in(source, include_content))
        .await
        .map_err(anyhow::Error::from)?
}

fn examples_in(mut source: Source, include_content: bool) -> Result<Vec<Example>, Error> {
    let mut manifest = source.manifest()?;
    // Older crates were published without explicit `[[example]]` entries;
    // cargo finds those in `examples/`, and so does completing the manifest.
    manifest
        .complete_from_abstract_filesystem(&source)
        .context("discovering crate targets")?;

    let products: Vec<_> = manifest
        .example
        .into_iter()
        .filter_map(|product| {
            let path = PathBuf::from(product.path?.trim_start_matches("./"));
            Some((product.name?, path, product.required_features))
        })
        .collect();
    // The example's directory too, for multi-file examples and shared modules.
    let unpack: BTreeSet<PathBuf> = products
        .iter()
        .flat_map(|(_, path, _)| [Some(path.as_path()), path.parent()])
        .flatten()
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .collect();
    let root = source.unpack(&unpack)?.to_owned();

    let mut examples = Vec::new();
    for (name, rel_path, required_features) in products {
        let abs_path = root.join(&rel_path);
        let content = if include_content {
            Some(std::fs::read_to_string(&abs_path)?)
        } else {
            None
        };
        examples.push(Example {
            name,
            path: abs_path.to_string_lossy().into_owned(),
            required_features,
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
        let fixture = crate::test_utils::fixture("itertools-0.14.0.zip")?;
        let _mock = env
            .server
            .mock("GET", "/crates/itertools/itertools-0.14.0.zip")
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
            ("examples/../../escape.rs", "outside"),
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

        let examples =
            find_examples(env.context(), "old", &semver::Version::new(0, 1, 0), true).await?;

        let names: Vec<&str> = examples.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["demo", "util"]);
        assert_eq!(
            examples[0].content.as_deref(),
            Some("mod util;\nfn main() {}")
        );
        assert!(Path::new(&examples[0].path).is_file());
        let unpacked = Path::new(&examples[0].path)
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        assert!(
            !unpacked.join("Cargo.toml").exists(),
            "only examples are unpacked"
        );
        assert!(!unpacked.parent().unwrap().join("escape.rs").exists());
        Ok(())
    }
}
