pub(crate) mod changelog;
pub(crate) mod crate_metadata;
pub(crate) mod docs_cache;
pub(crate) mod find_examples;
pub(crate) mod get_docs;
pub(crate) mod get_item;
pub(crate) mod get_source;
pub(crate) mod inspect_feature_flags;
pub(crate) mod items;
pub(crate) mod list_implementors;
pub(crate) mod list_impls;
pub(crate) mod list_methods;
pub(crate) mod list_module;
pub(crate) mod manifest_dependencies;
pub(crate) mod paths;
pub(crate) mod readme;
pub(crate) mod reexports;
pub(crate) mod render;
pub(crate) mod search_items;
pub(crate) mod status;

use crate::errors::Error;
use anyhow::Result;
use futures_util::TryStreamExt as _;
use reqwest::{StatusCode, Url, header};
use std::{
    io,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};
use tokio::{fs::File, io::AsyncWriteExt as _};
use tokio_util::io::StreamReader;

const APP_USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"));

pub(crate) static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent(APP_USER_AGENT)
        // No total timeout: large rustdoc JSON downloads can take a while on
        // slow links. A stalled connection still fails instead of hanging.
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()
        .expect("can't create request client & connection pool")
});

/// standard method for crates.io index to get the folder for a crate,
/// given a crate name.
fn dir_for_crate(output_path: &Path, name: &str, version: &str) -> PathBuf {
    let mut path = output_path.to_owned();
    let name_lower = name.to_ascii_lowercase();
    match name_lower.len() {
        1 => path.push("1"),
        2 => path.push("2"),
        3 => path.extend(["3", &name_lower[..1]]),
        _ => path.extend([&name_lower[0..2], &name_lower[2..4]]),
    }
    path.push(name_lower);
    path.push(version);
    path
}

pub(crate) enum Download {
    /// The server answered `304 Not Modified` to our `If-None-Match`.
    NotModified,
    Downloaded {
        etag: Option<String>,
    },
}

/// Download `url` to `target_path`, through a temp file in `tmp_dir`. With
/// `etag`, sends `If-None-Match` and leaves `target_path` untouched when the
/// server answers `304`.
async fn download(
    url: Url,
    target_path: &Path,
    tmp_dir: &Path,
    etag: Option<&str>,
) -> Result<Download, Error> {
    let mut request = CLIENT.get(url.clone());
    if let Some(etag) = etag {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let response = request.send().await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(Error::VersionNotFound(url));
    }
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(Download::NotModified);
    }
    let response = response.error_for_status()?;
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let stream = response.bytes_stream().map_err(io::Error::other);

    let mut reader = StreamReader::new(stream);
    // Write to a temp file and rename it into place, so concurrent callers
    // never see a half-written file and an aborted download leaves nothing.
    let tmp = tempfile::NamedTempFile::new_in(tmp_dir)?;
    let mut file = File::from_std(tmp.reopen()?);

    tokio::io::copy(&mut reader, &mut file).await?;
    file.flush().await?;
    drop(file);
    tmp.persist(target_path).map_err(|e| e.error)?;

    Ok(Download::Downloaded { etag })
}
