use crate::{
    client::{CLIENT, dir_for_crate, download},
    context::{Context, DocsKey},
    errors::Error,
};
use anyhow::{Context as _, Result};
use cargo_manifest::AbstractFilesystem;
use std::{
    collections::BTreeSet,
    io::{self, Cursor, Read as _},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::fs;
use tracing::{debug, instrument};
use zip::{ZipArchive, result::ZipError};

/// The crates.io index config: cargo's cached copy if there is one, otherwise
/// fetched from the index. Not written to cargo's cache.
async fn index_config(context: &Context) -> Result<crates_index::IndexConfig, Error> {
    if let Ok(config) = context.crates_io_index.index_config() {
        return Ok(config);
    }
    let request = context
        .crates_io_index
        .make_config_request()
        .map_err(anyhow::Error::from)?
        .body(())
        .map_err(anyhow::Error::from)?;
    debug!(url = %request.uri(), "fetching index config");
    // Only the URL is used: the request's headers ask for gzip, which our
    // client doesn't decode.
    let response = CLIENT
        .get(request.uri().to_string())
        .send()
        .await?
        .error_for_status()?;
    let response = http::Response::builder()
        .status(response.status().as_u16())
        .body(response.bytes().await?.to_vec())
        .map_err(anyhow::Error::from)?;
    Ok(context
        .crates_io_index
        .parse_config_response(response, false)
        .map_err(anyhow::Error::from)?)
}

/// Download the release's source zip into the cache, unless it's there.
#[instrument(skip(context))]
async fn fetch_zip(
    context: &Context,
    krate: &str,
    version: &semver::Version,
) -> Result<PathBuf, Error> {
    let version = version.to_string();
    let target_dir = dir_for_crate(&context.config().cache_dir, krate, &version);
    let target_path = target_dir.join("source.zip");

    if fs::try_exists(&target_path).await? {
        debug!(target_path = %target_path.display(), "found source zip");
        return Ok(target_path);
    }

    fs::create_dir_all(&target_dir).await?;
    let index_config = context
        .index_config
        .get_or_try_init(|| index_config(context))
        .await?;
    // shortcut: crates.io serves every release as a zip next to its `.crate`
    // (`{dl}/{name}/{name}-{version}.zip`), which can be read without
    // unpacking. The index's `dl` only describes the `.crate`, and other
    // registries may have no zip; upgrade if we ever support them.
    if index_config.dl.contains('{') {
        return Err(anyhow::anyhow!("unsupported download template {}", index_config.dl).into());
    }
    let dl = index_config.dl.trim_end_matches('/');
    let url = format!("{dl}/{krate}/{krate}-{version}.zip")
        .parse()
        .context("invalid download url")?;

    debug!(%url, target_path=%target_path.display(), "downloading crate source");
    download(url, &target_path, None).await?;

    Ok(target_path)
}

/// A crate release's source, read from its zip in memory. Paths are relative
/// to the package root, like `Cargo.toml` or `examples/demo.rs`.
pub(crate) struct Source {
    archive: ZipArchive<Cursor<Vec<u8>>>,
    /// Where [`Source::unpack`] writes files.
    unpack_dir: PathBuf,
}

#[instrument(skip(context))]
pub(crate) async fn fetch_source(
    context: &Context,
    krate: &str,
    version: &semver::Version,
) -> Result<Source, Error> {
    let zip = fetch_zip(context, krate, version).await?;
    let archive = ZipArchive::new(Cursor::new(fs::read(&zip).await?))?;
    Ok(Source {
        archive,
        unpack_dir: zip.with_file_name("source"),
    })
}

impl Source {
    /// Contents of the file at `path`, `None` if the crate has no such file.
    pub(crate) fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut file = match self.archive.by_name(path.trim_start_matches("./")) {
            Ok(file) => file,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut content = Vec::new();
        file.read_to_end(&mut content)?;
        Ok(Some(content))
    }

    /// The crate's `Cargo.toml`, as published (cargo normalizes it).
    pub(crate) fn manifest(&mut self) -> Result<cargo_manifest::Manifest, Error> {
        const CARGO_TOML: &str = "Cargo.toml";
        let bytes = self
            .read(CARGO_TOML)?
            .ok_or_else(|| Error::MissingSourceFile(CARGO_TOML.into()))?;
        Ok(cargo_manifest::Manifest::from_slice(&bytes).context("parsing Cargo.toml")?)
    }

    /// Write the files at or under `paths` to disk, for callers that hand out
    /// file paths. Files already there are kept. Returns the directory the
    /// paths are relative to.
    pub(crate) fn unpack(&mut self, paths: &BTreeSet<PathBuf>) -> Result<&Path, Error> {
        for index in 0..self.archive.len() {
            let mut file = self.archive.by_index(index)?;
            // `enclosed_name` rejects `..` and absolute paths.
            let Some(name) = file.enclosed_name() else {
                continue;
            };
            if !file.is_file() || !paths.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            let target = self.unpack_dir.join(&name);
            if target.exists() {
                continue;
            }
            let parent = target.parent().expect("joined onto unpack_dir");
            std::fs::create_dir_all(parent)?;
            // Write next to the target and rename into place, so concurrent
            // callers never read a half-written file.
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            io::copy(&mut file, &mut tmp)?;
            tmp.persist(&target).map_err(|e| e.error)?;
        }
        Ok(&self.unpack_dir)
    }
}

/// Lets cargo-manifest discover targets (`examples/*.rs`, ...) in the zip.
impl AbstractFilesystem for Source {
    fn file_names_in<T: AsRef<Path>>(&self, rel_path: T) -> io::Result<BTreeSet<Box<str>>> {
        let dir = rel_path.as_ref().to_string_lossy();
        let prefix = match dir.trim_start_matches("./").trim_end_matches('/') {
            "" | "." => String::new(),
            dir => format!("{dir}/"),
        };
        let names: BTreeSet<Box<str>> = self
            .archive
            .file_names()
            .filter_map(Result::ok)
            .filter_map(|name| {
                let rest = name.strip_prefix(prefix.as_str())?;
                let first = rest.split('/').next().filter(|n| !n.is_empty())?;
                Some(first.into())
            })
            .collect();
        if names.is_empty() && !prefix.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(names)
    }
}

/// Fetch the crate's source (if needed) and parse its `Cargo.toml`. Pure
/// parser — does not shell out to `cargo`. Returns `VersionNotFound` when the
/// crate/version isn't on crates.io.
#[instrument(skip(context))]
pub(crate) async fn fetch_cargo_manifest(
    context: &Context,
    krate: &str,
    version: &semver::Version,
) -> Result<Arc<cargo_manifest::Manifest>, Error> {
    let key = DocsKey {
        name: krate.to_string(),
        version: version.to_owned(),
        target: None,
    };

    let docs = context
        .cargo_manifest_cache
        .entry(key)
        .or_try_insert_with::<_, Error>(async move {
            Ok(Arc::new(
                fetch_source(context, krate, version).await?.manifest()?,
            ))
        })
        .await?
        .into_value();

    Ok(docs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{fixture, test_env};

    #[tokio::test]
    async fn test_success() -> Result<()> {
        let mut env = test_env().await?;

        let version = semver::Version::new(0, 8, 9);
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.zip")
            .with_status(200)
            .with_body_from_file(fixture("axum-0.8.9.zip")?)
            .create();

        let mut source = fetch_source(env.context(), "axum", &version).await?;

        let cargo_toml = String::from_utf8(source.read("Cargo.toml")?.expect("Cargo.toml"))?;
        assert!(cargo_toml.contains("name = \"axum\""));
        assert!(cargo_toml.contains("version = \"0.8.9\""));
        assert!(source.read("no-such-file")?.is_none());
        assert_eq!(source.manifest()?.package.unwrap().name, "axum");

        Ok(())
    }

    #[tokio::test]
    async fn concurrent_fetches_see_complete_source() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 8, 9);
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.zip")
            .with_body_from_file(fixture("axum-0.8.9.zip")?)
            .create();

        let fetches = (0..16).map(|_| fetch_source(env.context(), "axum", &version));
        for source in futures_util::future::join_all(fetches).await {
            let mut source = source?;
            assert!(source.read("Cargo.toml")?.is_some());
            assert!(source.read("README.md")?.is_some());
        }
        Ok(())
    }

    #[tokio::test]
    async fn lists_directories_for_target_discovery() -> Result<()> {
        let mut env = test_env().await?;
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.zip")
            .with_body_from_file(fixture("axum-0.8.9.zip")?)
            .create();
        let source = fetch_source(env.context(), "axum", &semver::Version::new(0, 8, 9)).await?;

        let root = source.file_names_in(".")?;
        assert!(root.contains("Cargo.toml"));
        assert!(root.contains("src"));
        assert!(source.file_names_in("src")?.contains("lib.rs"));
        assert_eq!(
            source.file_names_in("no-such-dir").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        Ok(())
    }
}
