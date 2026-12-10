use crate::{
    APP_NAME,
    client::{get_docs::LoadedDocs, status::Status},
};
use anyhow::Result;
use directories::BaseDirs;
use moka::future::Cache;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::fs;

#[derive(PartialEq, Eq, Hash)]
pub(crate) struct DocsKey {
    pub(crate) name: String,
    pub(crate) version: semver::Version,
    pub(crate) target: Option<String>,
}

/// How long found versions are cached in memory. "Not found" isn't cached,
/// so a crate published just now shows up on the next lookup.
const RESOLVER_CACHE_TTL: Duration = Duration::from_secs(3600);
type ResolverKey = (String, semver::VersionReq);

/// Parsed rustdoc JSON is large (aws-sdk-ec2: ~340k items, ~4 GB), so the
/// cache is bounded by item count, roughly one huge crate or many small ones.
const RUSTDOC_CACHE_MAX_ITEMS: u64 = 400_000;
/// Unused parsed docs are dropped after this long.
const RUSTDOC_CACHE_IDLE: Duration = Duration::from_secs(30 * 60);
/// Temp files this old were left behind by a killed process; nothing still
/// writes to them.
const STALE_TMP_FILE: Duration = Duration::from_secs(24 * 3600);
/// Log files are kept this long.
const LOG_RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);

pub(crate) struct Context {
    config: Config,
    /// Base URL of docs.rs. Only tests point it elsewhere.
    pub(crate) docs_rs_server: Url,
    pub(crate) resolver_cache: Cache<ResolverKey, Status>,
    pub(crate) rustdoc_json_cache: Cache<DocsKey, Arc<LoadedDocs>>,
    pub(crate) cargo_manifest_cache: Cache<DocsKey, Arc<cargo_manifest::Manifest>>,
    /// Base URL crate sources are downloaded from. Only tests point it
    /// elsewhere.
    pub(crate) static_crates_io: Url,
}

impl Context {
    pub(crate) async fn new(config: Config) -> Result<Self> {
        fs::create_dir_all(&config.cache_dir).await?;
        let tmp_dir = config.cache_dir.join(TMP_DIR);
        fs::create_dir_all(&tmp_dir).await?;
        remove_old_files(&tmp_dir, STALE_TMP_FILE).await;
        if let Some(log_dir) = &config.log_dir {
            remove_old_files(log_dir, LOG_RETENTION).await;
        }

        Ok(Self {
            resolver_cache: Cache::builder().time_to_live(RESOLVER_CACHE_TTL).build(),
            rustdoc_json_cache: Cache::builder()
                .max_capacity(RUSTDOC_CACHE_MAX_ITEMS)
                .weigher(|_, docs: &Arc<LoadedDocs>| {
                    docs.index.len().try_into().unwrap_or(u32::MAX)
                })
                .time_to_idle(RUSTDOC_CACHE_IDLE)
                .build(),
            cargo_manifest_cache: Cache::builder().build(),
            static_crates_io: Url::parse("https://static.crates.io").expect("valid url"),
            docs_rs_server: Url::parse("https://docs.rs").expect("valid url"),
            config,
        })
    }
    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    /// Where downloads are written before they're renamed into place. Inside
    /// the cache dir, so the rename stays on one filesystem.
    pub(crate) fn tmp_dir(&self) -> PathBuf {
        self.config.cache_dir.join(TMP_DIR)
    }
}

const TMP_DIR: &str = "_tmp";

/// Delete files in `dir` not modified for `max_age`: temp files left by a
/// killed process (SIGKILL, Ctrl-C in the CLI), and old logs. Best effort:
/// another process may be cleaning up at the same time.
async fn remove_old_files(dir: &Path, max_age: Duration) {
    let Ok(mut entries) = fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let stale = entry
            .metadata()
            .await
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if stale {
            let _ = fs::remove_file(entry.path()).await;
        }
    }
}

/// Settings from the config file, falling back to the defaults below.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Directory for cached rustdoc JSON and manifests.
    pub(crate) cache_dir: PathBuf,
    /// Directory for rolling log files. No log files without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) log_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cache_dir: BaseDirs::new()
                .expect("can't find base dirs")
                .cache_dir()
                .join(APP_NAME),
            log_dir: None,
        }
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("cache_dir", &self.cache_dir.display())
            .field("log_dir", &self.log_dir.as_deref().map(Path::display))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[tokio::test]
    async fn removes_only_stale_tmp_and_log_files() -> Result<()> {
        let cache_dir = tempfile::TempDir::new()?;
        let tmp_dir = cache_dir.path().join(TMP_DIR);
        std::fs::create_dir_all(&tmp_dir)?;
        let log_dir = tempfile::TempDir::new()?;
        let old_file = |path: PathBuf, age: Duration| -> Result<PathBuf> {
            std::fs::File::create(&path)?
                .set_modified(SystemTime::now() - age - Duration::from_secs(60))?;
            Ok(path)
        };
        let stale = old_file(tmp_dir.join(".tmpstale"), STALE_TMP_FILE)?;
        let fresh = old_file(tmp_dir.join(".tmpfresh"), Duration::ZERO)?;
        let old_log = old_file(log_dir.path().join("old.log"), LOG_RETENTION)?;
        let recent_log = old_file(log_dir.path().join("recent.log"), STALE_TMP_FILE)?;

        let config = Config {
            cache_dir: cache_dir.path().to_path_buf(),
            log_dir: Some(log_dir.path().to_path_buf()),
        };
        let context = Context::new(config).await?;

        assert_eq!(context.tmp_dir(), tmp_dir);
        assert!(!stale.exists());
        assert!(fresh.exists());
        assert!(!old_log.exists());
        assert!(recent_log.exists());
        Ok(())
    }
}
