use crate::{
    APP_NAME,
    client::{get_docs::LoadedDocs, status::Status},
};
use anyhow::Result;
use clap::Args;
use directories::BaseDirs;
use moka::future::Cache;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf, sync::Arc, time::Duration};
use tokio::{fs, sync::OnceCell};

#[derive(PartialEq, Eq, Hash)]
pub(crate) struct DocsKey {
    pub(crate) name: String,
    pub(crate) version: semver::Version,
    pub(crate) target: Option<String>,
}

/// How long version resolution results are cached in memory.
const RESOLVER_CACHE_TTL: Duration = Duration::from_secs(3600);

pub(crate) struct Context {
    config: Config,
    /// Base URL of docs.rs. Only tests point it elsewhere.
    pub(crate) docs_rs_server: Url,
    pub(crate) resolver_cache: Cache<(String, semver::VersionReq), Arc<Option<Status>>>,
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
            resolver_cache: Cache::builder().time_to_live(RESOLVER_CACHE_TTL).build(),
            rustdoc_json_cache: Cache::builder().build(),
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

/// Global command-line options. Every option is optional so that an unset flag
/// falls through to the config file, the environment, or the built-in default
/// (in that order of precedence). The flag names line up 1:1 with the
/// [`Config`] fields so clap's output can be merged straight into figment.
#[derive(Clone, Args, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Directory for cached rustdoc JSON and manifests.
    #[arg(
        long,
        value_name = "DIR",
        default_value_os_t = BaseDirs::new().expect("can't find base dirs").cache_dir().join(APP_NAME)
    )]
    pub(crate) cache_dir: PathBuf,

    /// Directory for rolling log files.
    #[arg(
        long,
        value_name = "DIR",
        default_value_os_t = BaseDirs::new().expect("can't find base dirs").cache_dir().join(APP_NAME).join("_logs"),
    )]
    pub(crate) log_dir: PathBuf,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("cache_dir", &self.cache_dir.display())
            .field("log_dir", &self.log_dir.display())
            .finish()
    }
}
