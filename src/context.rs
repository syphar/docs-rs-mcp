use crate::{
    APP_NAME,
    client::{get_docs::LoadedDocs, status::Status},
};
use anyhow::Result;
use directories::BaseDirs;
use moka::{Expiry, future::Cache};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{fs, sync::OnceCell};

#[derive(PartialEq, Eq, Hash)]
pub(crate) struct DocsKey {
    pub(crate) name: String,
    pub(crate) version: semver::Version,
    pub(crate) target: Option<String>,
}

/// How long version resolution results are cached in memory.
const RESOLVER_CACHE_TTL: Duration = Duration::from_secs(3600);
/// Shorter for "not found", so a crate published just now shows up soon.
const RESOLVER_NOT_FOUND_TTL: Duration = Duration::from_secs(5 * 60);

type ResolverKey = (String, semver::VersionReq);

struct ResolverExpiry;

impl Expiry<ResolverKey, Arc<Option<Status>>> for ResolverExpiry {
    fn expire_after_create(
        &self,
        _key: &ResolverKey,
        status: &Arc<Option<Status>>,
        _created_at: Instant,
    ) -> Option<Duration> {
        Some(if status.is_some() {
            RESOLVER_CACHE_TTL
        } else {
            RESOLVER_NOT_FOUND_TTL
        })
    }
}

/// Parsed rustdoc JSON is large (aws-sdk-ec2: ~340k items, ~4 GB), so the
/// cache is bounded by item count, roughly one huge crate or many small ones.
const RUSTDOC_CACHE_MAX_ITEMS: u64 = 400_000;
/// Unused parsed docs are dropped after this long.
const RUSTDOC_CACHE_IDLE: Duration = Duration::from_secs(30 * 60);

pub(crate) struct Context {
    config: Config,
    /// Base URL of docs.rs. Only tests point it elsewhere.
    pub(crate) docs_rs_server: Url,
    pub(crate) resolver_cache: Cache<ResolverKey, Arc<Option<Status>>>,
    pub(crate) rustdoc_json_cache: Cache<DocsKey, Arc<LoadedDocs>>,
    pub(crate) cargo_manifest_cache: Cache<DocsKey, Arc<cargo_manifest::Manifest>>,
    /// The crates.io index, located in cargo's cache (`$CARGO_HOME`).
    pub(crate) crates_io_index: crates_index::SparseIndex,
    /// The index's `config.json`, loaded once on the first crate download.
    pub(crate) index_config: OnceCell<crates_index::IndexConfig>,
}

impl Context {
    pub(crate) async fn new(config: Config) -> Result<Self> {
        fs::create_dir_all(&config.cache_dir).await?;
        fs::create_dir_all(&config.log_dir).await?;

        Ok(Self {
            resolver_cache: Cache::builder().expire_after(ResolverExpiry).build(),
            rustdoc_json_cache: Cache::builder()
                .max_capacity(RUSTDOC_CACHE_MAX_ITEMS)
                .weigher(|_, docs: &Arc<LoadedDocs>| {
                    docs.index.len().try_into().unwrap_or(u32::MAX)
                })
                .time_to_idle(RUSTDOC_CACHE_IDLE)
                .build(),
            cargo_manifest_cache: Cache::builder().build(),
            crates_io_index: crates_index::SparseIndex::new_cargo_default()?,
            index_config: OnceCell::new(),
            docs_rs_server: Url::parse("https://docs.rs").expect("valid url"),
            config,
        })
    }
    pub(crate) fn config(&self) -> &Config {
        &self.config
    }
}

/// Settings from the config file, falling back to the defaults below.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Directory for cached rustdoc JSON and manifests.
    pub(crate) cache_dir: PathBuf,
    /// Directory for rolling log files.
    pub(crate) log_dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        let cache_dir = BaseDirs::new()
            .expect("can't find base dirs")
            .cache_dir()
            .join(APP_NAME);
        Self {
            log_dir: cache_dir.join("_logs"),
            cache_dir,
        }
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("cache_dir", &self.cache_dir.display())
            .field("log_dir", &self.log_dir.display())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_found_versions_expire_sooner() {
        let key = (String::new(), semver::VersionReq::STAR);
        let found = Arc::new(Some(Status {
            doc_status: true,
            version: semver::Version::new(1, 0, 0),
        }));
        let expire = |status| ResolverExpiry.expire_after_create(&key, status, Instant::now());
        assert_eq!(expire(&found), Some(RESOLVER_CACHE_TTL));
        assert_eq!(expire(&Arc::new(None)), Some(RESOLVER_NOT_FOUND_TTL));
    }
}
