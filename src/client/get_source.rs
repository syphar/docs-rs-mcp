use crate::{
    client::{CLIENT, dir_for_crate, download},
    context::{Context, DocsKey},
    errors::Error,
};
use anyhow::{Context as _, Result, bail};
use flate2::read::GzDecoder;
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
};
use tar::Archive;
use tokio::{fs, task::spawn_blocking};
use tracing::{debug, instrument};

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

#[instrument(skip(context))]
pub(crate) async fn fetch_crate(
    context: &Context,
    krate: &str,
    version: &semver::Version,
) -> Result<PathBuf, Error> {
    let config = context.config();
    let version = version.to_string();

    let target_dir = dir_for_crate(&config.cache_dir, krate, &version);
    let target_path = target_dir.join("source").with_extension("crate");

    if fs::try_exists(&target_path).await? {
        debug!(target_path = %target_path.display(), "found crate file");
        return Ok(target_path);
    }

    fs::create_dir_all(&target_dir).await?;
    let index_config = context
        .index_config
        .get_or_try_init(|| index_config(context))
        .await?;
    let url = index_config
        .download_url(krate, &version)
        .context("the index's download URL needs a checksum, which isn't supported")?;
    let url = url.parse().context("invalid download url")?;

    debug!(%url, target_path=%target_path.display(), "downloading crate source");

    download(url, &target_path, None).await?;

    Ok(target_path)
}

#[instrument(skip(path), fields(path=%path.as_ref().display()))]
async fn extract_source(path: impl AsRef<Path>, name: &str, version: &str) -> Result<PathBuf> {
    let path = path.as_ref().to_path_buf();
    let output_dir = path.parent().unwrap().join("extracted");
    let source_path = output_dir.join(format!("{name}-{version}"));

    if source_path.is_dir() {
        return Ok(source_path);
    }

    debug!("unpacking crate archive");

    spawn_blocking(move || -> Result<PathBuf> {
        use std::fs;

        fs::create_dir_all(&output_dir)?;

        // Unpack into a temporary directory and rename the result into place,
        // so concurrent callers never read a partially unpacked source tree.
        let tmp = tempfile::tempdir_in(&output_dir)?;
        let tar_gz = File::open(&path)
            .with_context(|| format!("opening crate archive {}", path.display()))?;
        let mut archive = Archive::new(GzDecoder::new(tar_gz));
        archive.unpack(tmp.path())?;

        let unpacked = tmp
            .path()
            .join(source_path.file_name().expect("has a name"));
        if !unpacked.is_dir() {
            bail!(
                "broken crate archive, missing source directory {:?}",
                source_path
            );
        };
        if let Err(err) = fs::rename(&unpacked, &source_path) {
            // Another caller finished first; its copy is identical.
            if !source_path.is_dir() {
                return Err(err.into());
            }
        }

        Ok(source_path)
    })
    .await?
}

#[instrument(skip(config))]
pub(crate) async fn fetch_source(
    config: &Context,
    krate: &str,
    version: &semver::Version,
) -> Result<PathBuf, Error> {
    let crate_file = fetch_crate(config, krate, version).await?;

    let version_str = version.to_string();
    let source_dir = extract_source(&crate_file, krate, &version_str).await?;

    Ok(source_dir)
}

#[instrument(skip_all, fields(source_dir=%source_dir.as_ref().display()))]
pub(crate) async fn parse_cargo_manifest(
    source_dir: impl AsRef<Path>,
) -> Result<cargo_manifest::Manifest, Error> {
    const CARGO_TOML: &str = "Cargo.toml";
    let cargo_toml = source_dir.as_ref().join(CARGO_TOML);
    if !tokio::fs::try_exists(&cargo_toml).await? {
        return Err(Error::MissingSourceFile(CARGO_TOML.into()));
    }

    let bytes = tokio::fs::read(&cargo_toml).await?;
    let manifest = cargo_manifest::Manifest::from_slice(&bytes).context("parsing Cargo.toml")?;
    Ok(manifest)
}

/// Convenience: fetch the crate archive (if needed), read `Cargo.toml`, and
/// parse it into the typed `cargo_manifest::Manifest`. Pure parser — does
/// not shell out to `cargo`. Returns `Ok(None)` when the crate/version isn't
/// on crates.io.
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
            let source_dir = fetch_source(context, krate, version).await?;

            Ok(Arc::new(parse_cargo_manifest(&source_dir).await?))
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
        let fixure_path = fixture("axum-0.8.9.crate")?;

        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.crate")
            .with_status(200)
            .with_body_from_file(&fixure_path)
            .create();

        let path = fetch_source(env.context(), "axum", &version).await?;

        assert!(path.exists());

        let cargo_toml = path.join("Cargo.toml");
        assert!(cargo_toml.exists());

        let cargo_toml = tokio::fs::read_to_string(cargo_toml).await?;
        assert!(cargo_toml.contains("name = \"axum\""));
        assert!(cargo_toml.contains("version = \"0.8.9\""));

        Ok(())
    }

    #[tokio::test]
    async fn concurrent_fetches_see_complete_source() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 8, 9);
        let _mock = env
            .server
            .mock("GET", "/crates/axum/axum-0.8.9.crate")
            .with_body_from_file(fixture("axum-0.8.9.crate")?)
            .create();

        let fetches = (0..16).map(|_| fetch_source(env.context(), "axum", &version));
        for path in futures_util::future::join_all(fetches).await {
            let path = path?;
            assert!(path.join("Cargo.toml").exists());
            assert!(path.join("README.md").exists());
        }
        // One index config fetch, shared by all downloads.
        env.index_config.assert();
        Ok(())
    }
}
