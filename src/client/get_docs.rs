use crate::{
    client::{
        Download, dir_for_crate, docs_cache, download, paths::ImportablePaths,
        status::get_docs_status,
    },
    context::{Context, DocsKey},
    errors::Error,
};
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::{
    ops::{Deref, RangeInclusive},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{fs, task::spawn_blocking};
use tracing::{debug, instrument, warn};

/// Rustdoc JSON format versions we can parse with the current `rustdoc_types`.
/// Formats in this range differ only in fields that are optional or missing
/// from older documents, so their meaning is unchanged. Formats before 57 also
/// need [`upgrade_pre_57`].
pub(crate) const SUPPORTED_FORMAT_VERSIONS: RangeInclusive<u32> =
    46..=rustdoc_types::FORMAT_VERSION;

/// How long a cached rustdoc JSON file is used before it's revalidated with
/// docs.rs.
const REVALIDATE_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);
/// How long a 404 for a release's rustdoc JSON is remembered. It only changes
/// when docs.rs builds or rebuilds the release, which can be right after
/// it's published.
const MISSING_TTL: Duration = Duration::from_secs(3600);

#[derive(Debug)]
pub(crate) struct LoadedDocs {
    docs: rustdoc_types::Crate,
    /// The paths each item can be imported by.
    pub(crate) importable: ImportablePaths,
    pub(crate) requested_target: Option<String>,
    pub(crate) resolved_target: Option<String>,
    pub(crate) target_fallback: bool,
}

impl Deref for LoadedDocs {
    type Target = rustdoc_types::Crate;

    fn deref(&self) -> &Self::Target {
        &self.docs
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct TargetResolution {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) requested_target: Option<String>,
    /// `None` means docs.rs served the crate author's default target, whose
    /// concrete triple is not exposed by the rustdoc JSON download endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resolved_target: Option<String>,
    pub(crate) target_fallback: bool,
}

impl LoadedDocs {
    /// Builds the path index, off the async runtime. A panic in
    /// trustfall-rustdoc-adapter becomes `Error::RustdocIndex`.
    pub(crate) async fn new(
        docs: rustdoc_types::Crate,
        requested_target: Option<String>,
        resolved_target: Option<String>,
        target_fallback: bool,
    ) -> Result<Self, Error> {
        let krate = docs.paths.get(&docs.root).map(|root| root.path.join("::"));
        let version = docs.crate_version.clone();
        let (docs, importable) = spawn_blocking(move || {
            let started = std::time::Instant::now();
            let importable = ImportablePaths::new(&docs);
            debug!(items = docs.index.len(), elapsed = ?started.elapsed(), "built path index");
            (docs, importable)
        })
        .await
        .map_err(|err| Error::RustdocIndex {
            krate: krate.unwrap_or_default(),
            version: version.unwrap_or_default(),
            message: panic_message(err),
        })?;
        Ok(Self {
            docs,
            importable,
            requested_target,
            resolved_target,
            target_fallback,
        })
    }

    /// Docs and path index from the docs cache, built earlier by `new`.
    fn from_cache(
        (docs, importable): (rustdoc_types::Crate, ImportablePaths),
        requested_target: Option<String>,
        resolved_target: Option<String>,
        target_fallback: bool,
    ) -> Self {
        Self {
            docs,
            importable,
            requested_target,
            resolved_target,
            target_fallback,
        }
    }

    pub(crate) fn target_resolution(&self) -> TargetResolution {
        TargetResolution {
            requested_target: self.requested_target.clone(),
            resolved_target: self.resolved_target.clone(),
            target_fallback: self.target_fallback,
        }
    }
}

/// The message a panicking task was given, or a generic one.
fn panic_message(err: tokio::task::JoinError) -> String {
    if !err.is_panic() {
        return err.to_string();
    }
    let panic = err.into_panic();
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panicked".to_string())
}

/// Decompressed contents of a cached rustdoc JSON file. Some builds on docs.rs
/// are compressed twice; those are decompressed again.
fn open_rustdoc_json(path: &Path) -> Result<Box<dyn std::io::Read>> {
    use std::io::{BufRead as _, BufReader};

    /// The first bytes of every zstd frame.
    const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

    let file = BufReader::new(std::fs::File::open(path)?);
    let mut json = BufReader::new(zstd::stream::read::Decoder::new(file)?);
    if json.fill_buf()?.starts_with(&ZSTD_MAGIC) {
        return Ok(Box::new(zstd::stream::read::Decoder::with_buffer(json)?));
    }
    Ok(Box::new(json))
}

/// read the format version from a rustdoc JSON file.
#[instrument(skip_all, fields(path=%path.as_ref().display()))]
async fn read_format_version_from_rustdoc_json(path: impl AsRef<Path>) -> Result<u32> {
    #[derive(Deserialize)]
    struct RustdocJson {
        format_version: u32,
    }

    let path = path.as_ref().to_path_buf();
    spawn_blocking(move || {
        let rustdoc_json: RustdocJson = serde_json::from_reader(open_rustdoc_json(&path)?)?;

        Ok(rustdoc_json.format_version)
    })
    .await?
}

/// build a rustdoc json download url.
///
/// We don't know the default target of the crate, so without specific target,
/// we leave it empty. Without `format_version`, docs.rs serves the newest
/// format it has for the build.
pub(crate) fn build_download_url(
    krate: &str,
    version: &str,
    target: Option<&str>,
    format_version: Option<u32>,
) -> String {
    let target = target.map(|t| format!("/{t}")).unwrap_or_default();
    let json = match format_version {
        Some(format_version) => format!("json/{format_version}.zst"),
        None => "json.zst".to_string(),
    };
    format!("/crate/{krate}/{version}{target}/{json}")
}

#[instrument(skip(context))]
async fn fetch_rustdoc_json(
    context: &Context,
    krate: &str,
    version: &semver::Version,
    target: Option<&str>,
) -> Result<PathBuf, Error> {
    let version = version.to_string();

    let target_dir = dir_for_crate(&context.config().cache_dir, krate, &version);
    let file_name = target.unwrap_or("default_target");
    let target_path = target_dir.join(format!("{file_name}.json.zst"));
    let etag_path = target_dir.join(format!("{file_name}.json.zst.etag"));
    let missing = MissingMarker {
        path: target_dir.join(format!("{file_name}.json.zst.missing")),
        release_dir: &target_dir,
        is_default_target: target.is_none(),
    };

    // docs.rs rebuilds docs of existing releases, so a cached file is
    // revalidated with its stored ETag once the ETag file's mtime (the last
    // successful check) is older than `REVALIDATE_AFTER`.
    let cached = fs::try_exists(&target_path).await?;
    let etag = if cached {
        if age(&etag_path)
            .await
            .is_some_and(|ago| ago < REVALIDATE_AFTER)
        {
            debug!(target_path = %target_path.display(), "found recently checked rustdoc json");
            return Ok(target_path);
        }
        fs::read_to_string(&etag_path).await.ok()
    } else {
        None
    };

    let url = |format_version| {
        context
            .docs_rs_server
            .join(&build_download_url(krate, &version, target, format_version))
            .context("can't build download url")
    };

    if !cached && missing.still_valid().await? {
        debug!(path = %missing.path.display(), "docs.rs had no rustdoc json");
        return Err(Error::VersionNotFound(url(None)?));
    }

    fs::create_dir_all(&target_dir).await?;
    // docs.rs can keep several formats per build. Prefer the one our
    // `rustdoc_types` was made for, and fall back to the newest it has.
    let pinned = url(Some(rustdoc_types::FORMAT_VERSION))?;
    debug!(url=%pinned, target_path=%target_path.display(), ?etag, "downloading rustdoc json");
    let tmp_dir = context.tmp_dir();
    let result = match download(pinned, &target_path, &tmp_dir, etag.as_deref()).await {
        Err(Error::VersionNotFound(_)) => {
            let url = url(None)?;
            debug!(%url, "pinned format not found, downloading newest format");
            download(url, &target_path, &tmp_dir, etag.as_deref()).await
        }
        result => result,
    };

    match result {
        Ok(Download::NotModified) => {
            debug!("cached rustdoc json is up to date");
            // Rewriting the same ETag bumps its mtime, restarting the TTL.
            if let Some(etag) = &etag {
                fs::write(&etag_path, etag).await?;
            }
        }
        // The file is already in place; a crash before the ETag is written
        // only costs one extra download next time.
        Ok(Download::Downloaded { etag }) => {
            MissingMarker::clear_release(&target_dir).await;
            // Parsed from the old JSON; the next load writes a new one.
            let json = target_path.clone();
            spawn_blocking(move || docs_cache::remove(&json))
                .await
                .map_err(anyhow::Error::from)?;
            match etag {
                Some(etag) => fs::write(&etag_path, etag).await?,
                None => {
                    let _ = fs::remove_file(&etag_path).await;
                }
            }
        }
        // Offline or docs.rs trouble: the cached copy is better than nothing.
        Err(err) if cached => warn!(?err, "can't revalidate cached rustdoc json, using it"),
        // Only a real 404 is remembered; network errors are retried.
        Err(err @ Error::VersionNotFound(_)) => {
            fs::write(&missing.path, b"").await?;
            return Err(err);
        }
        Err(err) => return Err(err),
    }

    Ok(target_path)
}

/// How long ago `path` was last written; `None` when it doesn't exist.
async fn age(path: &Path) -> Option<Duration> {
    let modified = fs::metadata(path).await.ok()?.modified().ok()?;
    modified.elapsed().ok()
}

/// docs.rs had no JSON for a target when last asked. Without it every load
/// would repeat the requests (crates built only for their own default
/// target, builds that failed).
struct MissingMarker<'a> {
    path: PathBuf,
    release_dir: &'a Path,
    is_default_target: bool,
}

impl MissingMarker<'_> {
    /// A target missing from a release that has docs only appears with a
    /// rebuild, and the rebuild's new default-target JSON clears the marker.
    /// Without any docs, the build may still be queued: ask again after
    /// `MISSING_TTL`.
    async fn still_valid(&self) -> std::io::Result<bool> {
        let Some(ago) = age(&self.path).await else {
            return Ok(false);
        };
        let has_docs = !self.is_default_target
            && fs::try_exists(self.release_dir.join("default_target.json.zst")).await?;
        Ok(has_docs || ago < MISSING_TTL)
    }

    /// New or rebuilt docs: targets missing before may exist now.
    async fn clear_release(release_dir: &Path) {
        let Ok(mut entries) = fs::read_dir(release_dir).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry
                .file_name()
                .to_string_lossy()
                .ends_with(".json.zst.missing")
            {
                let _ = fs::remove_file(entry.path()).await;
            }
        }
    }
}

/// Fetch rustdoc JSON for `(krate, version, target)`. On a 404 for the
/// requested `target`, transparently retries with `target = None`, which
/// resolves to whichever target the crate author marked as default in their
/// docs.rs metadata (served by docs.rs at `/crate/<k>/<v>/json.zst` without
/// a platform segment). Assumes the crate's API is the same across targets,
/// which holds for crates that don't gate items on `#[cfg(target_os = ...)]`.
///
/// When even the crate's default build has no rustdoc JSON, returns
/// `NoMatchingVersion` for an unknown crate or version, `NoRustdocJson` for
/// a release docs.rs has without JSON.
/// Why docs.rs had no rustdoc JSON (`VersionNotFound`): no such release, or
/// one without JSON. Asks docs.rs, so only for that error; if that fails
/// too, the original error stays.
async fn explain_missing(
    context: &Context,
    krate: &str,
    version: &semver::Version,
    err: Error,
) -> Error {
    let Error::VersionNotFound(_) = err else {
        return err;
    };
    let Ok(exact) = semver::VersionReq::parse(&format!("={version}")) else {
        return err;
    };
    match get_docs_status(context, krate, &exact).await {
        Ok(status) => Error::NoRustdocJson {
            krate: krate.to_string(),
            version: version.clone(),
            build_failed: !status.doc_status,
        },
        Err(no_version @ Error::NoMatchingVersion { .. }) => no_version,
        Err(_) => err,
    }
}

#[instrument(skip(context))]
pub(crate) async fn get_docs(
    context: &Context,
    krate: &str,
    version: &semver::Version,
    target: Option<&str>,
) -> Result<Arc<LoadedDocs>, Error> {
    let key = DocsKey {
        name: krate.to_string(),
        version: version.to_owned(),
        target: target.map(|t| t.to_string()),
    };

    Ok(context
        .rustdoc_json_cache
        .entry(key)
        .or_try_insert_with::<_, Error>(async move {
            let fetched = match fetch_rustdoc_json(context, krate, version, target).await {
                Err(Error::VersionNotFound(_)) if target.is_some() => {
                    fetch_rustdoc_json(context, krate, version, None)
                        .await
                        .map(|p| (p, None, true))
                }
                other => other.map(|p| (p, target.map(str::to_string), false)),
            };
            let (path, resolved_target, target_fallback) = match fetched {
                Ok(fetched) => fetched,
                Err(err) => return Err(explain_missing(context, krate, version, err).await),
            };

            // Parse the file in a single pass and read `format_version` off the
            // result. `format_version` is the last field of the rustdoc JSON
            // object, so reading it separately would require decompressing and
            // tokenizing the whole file a second time. If parsing fails we fall
            // back to reading just the version, which lets us report an
            // unsupported-version error precisely instead of a raw parse error.
            let cached = {
                let path = path.clone();
                spawn_blocking(move || docs_cache::load(&path))
                    .await
                    .map_err(anyhow::Error::from)?
            };
            if let Some(cached) = cached {
                return Ok(Arc::new(LoadedDocs::from_cache(
                    cached,
                    target.map(str::to_string),
                    resolved_target,
                    target_fallback,
                )));
            }
            match parse_rustdoc_json(&path).await {
                Ok(docs) if SUPPORTED_FORMAT_VERSIONS.contains(&docs.format_version) => {
                    let docs = Arc::new(
                        LoadedDocs::new(
                            docs,
                            target.map(str::to_string),
                            resolved_target,
                            target_fallback,
                        )
                        .await?,
                    );
                    let (stored, tmp_dir) = (docs.clone(), context.tmp_dir());
                    spawn_blocking(move || {
                        docs_cache::store(&path, &tmp_dir, &stored.docs, &stored.importable);
                    })
                    .await
                    .map_err(anyhow::Error::from)?;
                    Ok(docs)
                }
                Ok(docs) => Err(Error::unsupported_format(
                    krate,
                    version,
                    docs.format_version,
                )),
                Err(parse_err) => {
                    let format_version = read_format_version_from_rustdoc_json(&path).await?;
                    if !SUPPORTED_FORMAT_VERSIONS.contains(&format_version) {
                        Err(Error::unsupported_format(krate, version, format_version))
                    } else {
                        Err(parse_err.into())
                    }
                }
            }
        })
        .await?
        .into_value())
}

#[instrument(skip_all, fields(path=%path.as_ref().display()))]
pub(crate) async fn parse_rustdoc_json(path: impl AsRef<Path>) -> Result<rustdoc_types::Crate> {
    let path = path.as_ref().to_path_buf();
    spawn_blocking(move || {
        let open = || open_rustdoc_json(&path);

        match serde_json::from_reader(open()?) {
            Ok(krate) => Ok(krate),
            Err(err) => {
                // Only older formats take this slower path through `Value`.
                let mut value: serde_json::Value = serde_json::from_reader(open()?)?;
                if !upgrade_pre_57(&mut value) {
                    return Err(err.into());
                }
                Ok(serde_json::from_value(value)?)
            }
        }
    })
    .await?
}

/// Bring formats 46 to 56 to the current types:
///   - format 57 added the required `ExternalCrate::path`; fill it in.
///   - format 54 turned `Item::attrs` from strings into `Attribute`s; keep
///     each string as `Attribute::Other`, as newer formats do for attributes
///     without their own variant.
///
/// Other changes since 46 were to attribute spellings, or made fields
/// optional, which the current types read as-is. Returns `false` if the
/// document isn't one of those formats.
fn upgrade_pre_57(value: &mut serde_json::Value) -> bool {
    let Some(format_version) = value["format_version"].as_u64() else {
        return false;
    };
    if !(46..57).contains(&format_version) {
        return false;
    }
    if format_version < 54
        && let Some(items) = value
            .get_mut("index")
            .and_then(serde_json::Value::as_object_mut)
    {
        let attrs = items
            .values_mut()
            .filter_map(|item| item.get_mut("attrs")?.as_array_mut())
            .flatten();
        for attr in attrs {
            if let Some(text) = attr.as_str() {
                *attr = serde_json::json!({ "other": text });
            }
        }
    }
    if let Some(crates) = value
        .get_mut("external_crates")
        .and_then(serde_json::Value::as_object_mut)
    {
        for krate in crates
            .values_mut()
            .filter_map(serde_json::Value::as_object_mut)
        {
            krate.entry("path").or_insert_with(|| "".into());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{TestEnv, fixture, test_env};
    use test_case::test_case;

    #[tokio::test]
    #[test_case(Some("test-target"))]
    #[test_case(None)]
    async fn test_success(target: Option<&str>) -> Result<()> {
        let mut env = test_env().await?;

        let version = semver::Version::new(0, 8, 9);
        let fixure_path = fixture("axum_0.8.9.json.zst")?;

        let _mock = env
            .server
            .mock(
                "GET",
                build_download_url(
                    "axum",
                    &version.to_string(),
                    target,
                    Some(rustdoc_types::FORMAT_VERSION),
                )
                .as_str(),
            )
            .with_status(200)
            .with_body_from_file(&fixure_path)
            .create();

        let docs = get_docs(env.context(), "axum", &version, target).await?;
        assert_eq!(docs.crate_version, Some(version.to_string()));

        let root = &docs.paths[&docs.root];
        assert_eq!(root.path, vec!["axum"]);
        assert_eq!(root.kind, rustdoc_types::ItemKind::Module);
        assert_eq!(docs.requested_target.as_deref(), target);
        assert_eq!(docs.resolved_target.as_deref(), target);
        assert!(!docs.target_fallback);

        Ok(())
    }

    #[tokio::test]
    async fn reports_target_fallback() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(0, 8, 9);
        let fixture_path = fixture("axum_0.8.9.json.zst")?;

        let _target_mocks = [Some(rustdoc_types::FORMAT_VERSION), None].map(|format_version| {
            env.server
                .mock(
                    "GET",
                    build_download_url(
                        "axum",
                        &version.to_string(),
                        Some("missing-target"),
                        format_version,
                    )
                    .as_str(),
                )
                .with_status(404)
                .create()
        });
        let _default_mock = env
            .server
            .mock(
                "GET",
                build_download_url(
                    "axum",
                    &version.to_string(),
                    None,
                    Some(rustdoc_types::FORMAT_VERSION),
                )
                .as_str(),
            )
            .with_status(200)
            .with_body_from_file(&fixture_path)
            .create();

        let docs = get_docs(env.context(), "axum", &version, Some("missing-target")).await?;

        assert_eq!(docs.requested_target.as_deref(), Some("missing-target"));
        assert_eq!(docs.resolved_target, None);
        assert!(docs.target_fallback);
        Ok(())
    }

    #[tokio::test]
    #[test_case("anyhow_1.0.98.json.zst", 46, "anyhow")]
    #[test_case("ravif_0.12.0.json.zst", 49, "ravif")]
    #[test_case("ra-ap-rustc_lexer_0.118.0.json.zst", 51, "ra_ap_rustc_lexer")]
    #[test_case("oxc_span_0.74.0.json.zst", 52, "oxc_span")]
    #[test_case("rand_0.9.2.json.zst", 54, "rand")]
    #[test_case("anyhow_1.0.100.json.zst", 56, "anyhow")]
    #[test_case("uuid_1.23.4.json.zst", 58, "uuid")]
    #[test_case("axum_0.8.9.json.zst", 61, "axum")]
    async fn parses_supported_format_versions(
        fixture_name: &str,
        format_version: u32,
        crate_name: &str,
    ) -> Result<()> {
        let docs = parse_rustdoc_json(fixture(fixture_name)?).await?;

        assert_eq!(docs.format_version, format_version);
        assert!(SUPPORTED_FORMAT_VERSIONS.contains(&docs.format_version));
        assert_eq!(docs.paths[&docs.root].path, vec![crate_name]);
        Ok(())
    }

    #[tokio::test]
    async fn parses_doubly_compressed_rustdoc_json() -> Result<()> {
        let once = std::fs::read(fixture("axum_0.8.9.json.zst")?)?;
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), zstd::encode_all(once.as_slice(), 0)?)?;

        let docs = parse_rustdoc_json(file.path()).await?;

        assert_eq!(docs.paths[&docs.root].path, vec!["axum"]);
        Ok(())
    }

    #[tokio::test]
    #[test_case(|| panic!("glob-imported item had no name"), "glob-imported item had no name")]
    #[test_case(|| panic!("{} had no name", "typedef"), "typedef had no name")]
    async fn panic_message_is_readable(task: fn(), expected: &str) {
        let err = spawn_blocking(task).await.unwrap_err();
        assert_eq!(panic_message(err), expected);
    }

    #[tokio::test]
    #[test_case(45, "a newer version of the crate may work")]
    #[test_case(rustdoc_types::FORMAT_VERSION + 1, "Update docs-rs-mcp")]
    async fn rejects_format_version_outside_supported_range(
        format_version: u32,
        advice: &str,
    ) -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(1, 0, 0);
        let body = zstd::encode_all(
            format!(r#"{{"format_version":{format_version}}}"#).as_bytes(),
            0,
        )?;

        let _pinned_mock = env
            .server
            .mock(
                "GET",
                build_download_url(
                    "old",
                    &version.to_string(),
                    None,
                    Some(rustdoc_types::FORMAT_VERSION),
                )
                .as_str(),
            )
            .with_status(404)
            .create();
        let _mock = env
            .server
            .mock(
                "GET",
                build_download_url("old", &version.to_string(), None, None).as_str(),
            )
            .with_status(200)
            .with_body(body)
            .create();

        let err = get_docs(env.context(), "old", &version, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::UnsupportedRustdocJsonVersion { format_version: v, .. } if v == format_version)
        );
        let message = err.to_string();
        assert!(message.contains("old 1.0.0"), "{message}");
        assert!(message.contains(advice), "{message}");
        Ok(())
    }

    #[tokio::test]
    async fn falls_back_to_newest_format_when_pinned_format_is_missing() -> Result<()> {
        let mut env = test_env().await?;
        let version = semver::Version::new(1, 0, 100);

        let pinned_mock = env
            .server
            .mock(
                "GET",
                build_download_url(
                    "anyhow",
                    &version.to_string(),
                    None,
                    Some(rustdoc_types::FORMAT_VERSION),
                )
                .as_str(),
            )
            .with_status(404)
            .create();
        let newest_mock = env
            .server
            .mock(
                "GET",
                build_download_url("anyhow", &version.to_string(), None, None).as_str(),
            )
            .with_status(200)
            .with_body_from_file(fixture("anyhow_1.0.100.json.zst")?)
            .create();

        let docs = get_docs(env.context(), "anyhow", &version, None).await?;

        assert_eq!(docs.format_version, 56);
        pinned_mock.assert();
        newest_mock.assert();
        Ok(())
    }

    fn pinned_url(krate: &str) -> String {
        build_download_url(krate, "1.0.0", None, Some(rustdoc_types::FORMAT_VERSION))
    }

    /// Download `body` with ETag `"v1"` into the cache, as a first load would.
    async fn cache_v1(env: &mut TestEnv) -> Result<PathBuf> {
        let mock = env
            .server
            .mock("GET", pinned_url("etagged").as_str())
            .with_header("etag", "\"v1\"")
            .with_body("one")
            .create();
        let path = fetch_rustdoc_json(env.context(), "etagged", &VERSION, None).await?;
        mock.assert();
        mock.remove();
        Ok(path)
    }

    const VERSION: semver::Version = semver::Version::new(1, 0, 0);

    /// Backdate the last check past `REVALIDATE_AFTER`, so the next load
    /// revalidates.
    fn expire(path: &Path) -> Result<()> {
        std::fs::File::options()
            .write(true)
            .open(path.with_file_name("default_target.json.zst.etag"))?
            .set_modified(std::time::SystemTime::now() - REVALIDATE_AFTER - REVALIDATE_AFTER)?;
        Ok(())
    }

    /// A parsed-docs cache file next to `json`, as `docs_cache` names them.
    fn parsed_cache(json: &Path) -> Result<PathBuf> {
        let parsed = json.with_file_name("default_target.0123456789abcdef.postcard.zst");
        std::fs::write(&parsed, b"")?;
        Ok(parsed)
    }

    fn etag_of(path: &Path) -> String {
        std::fs::read_to_string(path.with_file_name("default_target.json.zst.etag")).unwrap()
    }

    #[tokio::test]
    async fn first_download_stores_the_etag() -> Result<()> {
        let mut env = test_env().await?;
        let path = cache_v1(&mut env).await?;

        assert_eq!(std::fs::read_to_string(&path)?, "one");
        assert_eq!(etag_of(&path), "\"v1\"");
        Ok(())
    }

    #[tokio::test]
    async fn not_modified_keeps_the_cached_file() -> Result<()> {
        let mut env = test_env().await?;
        let cached = cache_v1(&mut env).await?;
        let parsed = parsed_cache(&cached)?;
        expire(&cached)?;
        let mock = env
            .server
            .mock("GET", pinned_url("etagged").as_str())
            .match_header("if-none-match", "\"v1\"")
            .with_status(304)
            .create();

        let path = fetch_rustdoc_json(env.context(), "etagged", &VERSION, None).await?;

        mock.assert();
        assert_eq!(std::fs::read_to_string(&path)?, "one");
        assert_eq!(etag_of(&path), "\"v1\"");
        assert!(parsed.exists(), "unchanged docs keep their parsed cache");
        Ok(())
    }

    #[tokio::test]
    async fn rebuilt_docs_replace_the_cached_file() -> Result<()> {
        let mut env = test_env().await?;
        let cached = cache_v1(&mut env).await?;
        let parsed = parsed_cache(&cached)?;
        expire(&cached)?;
        let mock = env
            .server
            .mock("GET", pinned_url("etagged").as_str())
            .match_header("if-none-match", "\"v1\"")
            .with_header("etag", "\"v2\"")
            .with_body("two")
            .create();

        let path = fetch_rustdoc_json(env.context(), "etagged", &VERSION, None).await?;

        mock.assert();
        assert_eq!(std::fs::read_to_string(&path)?, "two");
        assert_eq!(etag_of(&path), "\"v2\"");
        assert!(!parsed.exists(), "the parsed cache of the old docs is gone");
        Ok(())
    }

    #[tokio::test]
    async fn failed_revalidation_uses_the_cached_file() -> Result<()> {
        let mut env = test_env().await?;
        let cached = cache_v1(&mut env).await?;
        expire(&cached)?;
        let mock = env
            .server
            .mock("GET", pinned_url("etagged").as_str())
            .with_status(500)
            .create();

        let path = fetch_rustdoc_json(env.context(), "etagged", &VERSION, None).await?;

        mock.assert();
        assert_eq!(std::fs::read_to_string(&path)?, "one");
        Ok(())
    }

    #[tokio::test]
    async fn recently_checked_docs_skip_the_request() -> Result<()> {
        let mut env = test_env().await?;
        cache_v1(&mut env).await?;
        let mock = env
            .server
            .mock("GET", pinned_url("etagged").as_str())
            .expect(0)
            .create();

        let path = fetch_rustdoc_json(env.context(), "etagged", &VERSION, None).await?;

        mock.assert();
        assert_eq!(std::fs::read_to_string(&path)?, "one");
        Ok(())
    }

    const LINUX: Option<&str> = Some("x86_64-unknown-linux-gnu");

    /// 404 mocks for both formats of `missing`'s Linux build.
    fn not_found(env: &mut TestEnv, expect: usize) -> Vec<mockito::Mock> {
        [Some(rustdoc_types::FORMAT_VERSION), None]
            .into_iter()
            .map(|format| {
                let url = build_download_url("missing", "1.0.0", LINUX, format);
                env.server
                    .mock("GET", url.as_str())
                    .with_status(404)
                    .expect(expect)
                    .create()
            })
            .collect()
    }

    #[test_case(200, r#"{"doc_status":true,"version":"1.0.0"}"#, "no rustdoc JSON for it: releases built before"; "old release")]
    #[test_case(200, r#"{"doc_status":false,"version":"1.0.0"}"#, "its docs build failed"; "failed build")]
    #[test_case(404, "", "docs.rs has no version of missing matching =1.0.0"; "no such version")]
    #[tokio::test]
    async fn missing_rustdoc_json_is_explained(
        status: usize,
        body: &str,
        expected: &str,
    ) -> Result<()> {
        let mut env = test_env().await?;
        let _json = not_found(&mut env, 1);
        // The fallback to the crate's default target 404s too.
        let _default: Vec<_> = [Some(rustdoc_types::FORMAT_VERSION), None]
            .into_iter()
            .map(|format| {
                let url = build_download_url("missing", "1.0.0", None, format);
                env.server
                    .mock("GET", url.as_str())
                    .with_status(404)
                    .create()
            })
            .collect();
        let _status = env
            .server
            .mock(
                "GET",
                mockito::Matcher::Regex(r"^/crate/missing/.*1\.0\.0/status\.json$".into()),
            )
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .create();
        let Err(err) = get_docs(env.context(), "missing", &VERSION, LINUX).await else {
            panic!("no docs");
        };
        assert!(err.to_string().contains(expected), "{err}");
        Ok(())
    }

    #[tokio::test]
    async fn missing_docs_are_remembered_for_a_while() -> Result<()> {
        let mut env = test_env().await?;

        let asked = not_found(&mut env, 1);
        let result = fetch_rustdoc_json(env.context(), "missing", &VERSION, LINUX).await;
        assert!(matches!(result, Err(Error::VersionNotFound(_))));
        asked.iter().for_each(|m| m.assert());
        asked.into_iter().for_each(|m| m.remove());

        // Within the hour: no request.
        let skipped = not_found(&mut env, 0);
        let result = fetch_rustdoc_json(env.context(), "missing", &VERSION, LINUX).await;
        assert!(matches!(result, Err(Error::VersionNotFound(_))));
        skipped.iter().for_each(|m| m.assert());
        skipped.into_iter().for_each(|m| m.remove());

        // Later, docs.rs has built it: the download clears the marker.
        let marker = dir_for_crate(&env.context().config().cache_dir, "missing", "1.0.0")
            .join("x86_64-unknown-linux-gnu.json.zst.missing");
        std::fs::File::options()
            .write(true)
            .open(&marker)?
            .set_modified(std::time::SystemTime::now() - MISSING_TTL - MISSING_TTL)?;
        let url = build_download_url(
            "missing",
            "1.0.0",
            LINUX,
            Some(rustdoc_types::FORMAT_VERSION),
        );
        let built = env
            .server
            .mock("GET", url.as_str())
            .with_body("{}")
            .create();
        fetch_rustdoc_json(env.context(), "missing", &VERSION, LINUX).await?;
        built.assert();
        assert!(!marker.exists());
        Ok(())
    }

    #[tokio::test]
    async fn missing_target_is_remembered_until_a_rebuild() -> Result<()> {
        let mut env = test_env().await?;
        let default = |env: &mut TestEnv, status: usize, etag: &str| {
            let url = build_download_url(
                "missing",
                "1.0.0",
                None,
                Some(rustdoc_types::FORMAT_VERSION),
            );
            env.server
                .mock("GET", url.as_str())
                .with_status(status)
                .with_header("etag", etag)
                .with_body("{}")
                .create()
        };
        // The release has docs, only not for Linux.
        let mock = default(&mut env, 200, "\"v1\"");
        let json = fetch_rustdoc_json(env.context(), "missing", &VERSION, None).await?;
        mock.remove();
        let asked = not_found(&mut env, 1);
        let result = fetch_rustdoc_json(env.context(), "missing", &VERSION, LINUX).await;
        assert!(matches!(result, Err(Error::VersionNotFound(_))));
        asked.into_iter().for_each(|m| m.remove());

        // Long past the hour, the target still isn't asked for.
        let marker = json.with_file_name("x86_64-unknown-linux-gnu.json.zst.missing");
        let long_ago = std::time::SystemTime::now() - REVALIDATE_AFTER - REVALIDATE_AFTER;
        std::fs::File::options()
            .write(true)
            .open(&marker)?
            .set_modified(long_ago)?;
        let skipped = not_found(&mut env, 0);
        let result = fetch_rustdoc_json(env.context(), "missing", &VERSION, LINUX).await;
        assert!(matches!(result, Err(Error::VersionNotFound(_))));
        skipped.iter().for_each(|m| m.assert());

        // Unchanged default docs keep the marker; a rebuild removes it.
        let etag = json.with_file_name("default_target.json.zst.etag");
        std::fs::File::options()
            .write(true)
            .open(&etag)?
            .set_modified(long_ago)?;
        let unchanged = default(&mut env, 304, "\"v1\"");
        fetch_rustdoc_json(env.context(), "missing", &VERSION, None).await?;
        unchanged.assert();
        unchanged.remove();
        assert!(marker.exists());
        std::fs::File::options()
            .write(true)
            .open(&etag)?
            .set_modified(long_ago)?;
        let rebuilt = default(&mut env, 200, "\"v2\"");
        fetch_rustdoc_json(env.context(), "missing", &VERSION, None).await?;
        rebuilt.assert();
        assert!(!marker.exists());
        Ok(())
    }

    #[tokio::test]
    async fn expired_check_revalidates_and_restarts_the_ttl() -> Result<()> {
        let mut env = test_env().await?;
        let path = cache_v1(&mut env).await?;
        let etag_path = path.with_file_name("default_target.json.zst.etag");
        expire(&path)?;
        let mock = env
            .server
            .mock("GET", pinned_url("etagged").as_str())
            .match_header("if-none-match", "\"v1\"")
            .with_status(304)
            .create();

        fetch_rustdoc_json(env.context(), "etagged", &VERSION, None).await?;

        mock.assert();
        let age = std::fs::metadata(&etag_path)?.modified()?.elapsed()?;
        assert!(age < std::time::Duration::from_secs(60), "{age:?}");
        Ok(())
    }
}
