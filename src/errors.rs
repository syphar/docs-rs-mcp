use crate::client::get_docs::SUPPORTED_FORMAT_VERSIONS;
use reqwest::Url;
use rmcp::ErrorData;
use std::{io, sync::Arc};

/// One `pub use other_crate::path::*;`.
#[derive(Clone, Debug)]
pub(crate) struct GlobSource {
    pub(crate) source_path: String,
    pub(crate) source_crate: String,
    pub(crate) source_version: Option<String>,
}

impl std::fmt::Display for GlobSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`pub use {}::*` (crate {}",
            self.source_path, self.source_crate
        )?;
        if let Some(version) = &self.source_version {
            write!(f, " {version}")?;
        }
        write!(f, ")")
    }
}

/// Cloneable, so errors from the moka caches (`Arc<Error>`) keep their variant.
#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("crate or version not found on {0}")]
    VersionNotFound(Url),

    #[error(
        "docs.rs has no version of {krate} matching {req}; check the exact crate name \
         and the requirement (\"*\" for the newest)"
    )]
    NoMatchingVersion { krate: String, req: String },

    #[error(
        "docs.rs has {krate} {version}, but no rustdoc JSON for it: {}; try another \
         version (resolve_version), or readme, changelog and find_examples, which read \
         the source",
        if *.build_failed {
            "its docs build failed"
        } else {
            "releases built before docs.rs made rustdoc JSON have none"
        }
    )]
    NoRustdocJson {
        krate: String,
        version: semver::Version,
        build_failed: bool,
    },

    #[error("missing source file in crate: {0}")]
    MissingSourceFile(String),

    #[error("missing metadata in crate: {0}")]
    MissingMetadata(String),

    #[error(
        "example `{name}` not found; {}",
        if closest.is_empty() {
            "find_examples without a name lists them".to_string()
        } else {
            format!("closest: {}", closest.join(", "))
        }
    )]
    ExampleNotFound { name: String, closest: Vec<String> },

    #[error("{0} not found")]
    ResourceNotFound(String),

    #[error("{}", unsupported_format_message(.krate, .version, *.format_version))]
    UnsupportedRustdocJsonVersion {
        krate: String,
        version: semver::Version,
        format_version: u32,
    },

    #[error("item not found: {0}")]
    ItemNotFound(String),

    #[error(
        "{path} exists (`pub use {source_path}`), but docs.rs's rustdoc JSON for this \
         crate lacks the item itself; read the crate's source instead"
    )]
    MissingFromRustdocJson { path: String, source_path: String },

    #[error(
        "{0} is a trait, not a type; get_item shows its methods, list_implementors \
         the types that implement it"
    )]
    TraitNotType(String),

    #[error("{path} is not a {expected}")]
    WrongKind {
        path: String,
        expected: &'static str,
    },

    #[error(
        "{path} re-exports {kind} {source_path} from crate {source_crate}{}; \
         look it up there",
        source_version.as_ref().map(|v| format!(" {v}")).unwrap_or_default()
    )]
    ExternalReexport {
        path: String,
        kind: String,
        source_path: String,
        source_crate: String,
        source_version: Option<String>,
    },

    #[error(
        "{path} is not in these docs, but could come from a glob re-export there: {}; \
         look it up in {}",
        globs.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "),
        if globs.len() == 1 { "that crate" } else { "those crates" }
    )]
    ExternalGlob {
        path: String,
        globs: Vec<GlobSource>,
    },

    /// trustfall-rustdoc-adapter panicked while indexing the crate.
    #[error(
        "can't work out the import paths of {krate} {version}: trustfall-rustdoc-adapter \
         failed on its rustdoc JSON ({message}). Please report this to docs-rs-mcp."
    )]
    RustdocIndex {
        krate: String,
        version: String,
        message: String,
    },

    #[error("http error: {0}")]
    Http(Arc<reqwest::Error>),

    #[error("i/o error: {0}")]
    Io(Arc<io::Error>),

    #[error("other error: {0}")]
    Other(Arc<anyhow::Error>),
}

impl Error {
    pub(crate) fn unsupported_format(
        krate: &str,
        version: &semver::Version,
        format_version: u32,
    ) -> Self {
        Error::UnsupportedRustdocJsonVersion {
            krate: krate.to_string(),
            version: version.clone(),
            format_version,
        }
    }

    /// `path` resolves, but to an item other than the `expected` kind.
    /// For tools that need a type: a trait gets pointed to the trait tools.
    pub(crate) fn not_a_type(path: &[&str], item: &rustdoc_types::Item) -> Self {
        match item.inner {
            rustdoc_types::ItemEnum::Trait(_) => Error::TraitNotType(path.join("::")),
            _ => Self::wrong_kind(path, "type"),
        }
    }

    pub(crate) fn wrong_kind(path: &[&str], expected: &'static str) -> Self {
        Error::WrongKind {
            path: path.join("::"),
            expected,
        }
    }
}

impl From<Error> for ErrorData {
    fn from(value: Error) -> Self {
        match value {
            Error::Http(_) | Error::Io(_) | Error::Other(_) | Error::RustdocIndex { .. } => {
                ErrorData::internal_error(value.to_string(), None)
            }
            _ => ErrorData::resource_not_found(value.to_string(), None),
        }
    }
}

// for moka cache api
impl From<Arc<Error>> for Error {
    fn from(value: Arc<Error>) -> Self {
        Arc::unwrap_or_clone(value)
    }
}

impl From<reqwest::Error> for Error {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(Arc::new(err))
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(err: zip::result::ZipError) -> Self {
        anyhow::Error::from(err)
            .context("reading crate source zip")
            .into()
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(Arc::new(err))
    }
}

impl From<anyhow::Error> for Error {
    fn from(err: anyhow::Error) -> Self {
        match err.downcast::<Error>() {
            Ok(our_err) => our_err,
            Err(err) => Self::Other(Arc::new(err)),
        }
    }
}

/// Too-old and too-new formats need opposite advice: only the server can be
/// updated, while old builds on docs.rs are never regenerated.
fn unsupported_format_message(
    krate: &str,
    version: &semver::Version,
    format_version: u32,
) -> String {
    let (min, max) = (
        SUPPORTED_FORMAT_VERSIONS.start(),
        SUPPORTED_FORMAT_VERSIONS.end(),
    );
    if format_version < *min {
        format!(
            "docs.rs only has rustdoc JSON format {format_version} for {krate} {version}; \
             this server reads formats {min}-{max}. Tell the user; a newer version of the \
             crate may work, and `readme` / `find_examples` still work for this one."
        )
    } else {
        format!(
            "docs.rs serves rustdoc JSON format {format_version} for {krate} {version}, \
             newer than this server supports ({min}-{max}). Update docs-rs-mcp."
        )
    }
}
