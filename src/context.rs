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
