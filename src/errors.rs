use crate::client::get_docs::SUPPORTED_FORMAT_VERSIONS;
use anyhow::anyhow;
use reqwest::Url;
use rmcp::ErrorData;
use std::{io, sync::Arc};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("crate or version not found on {0}")]
    VersionNotFound(Url),

    #[error("missing source file in crate: {0}")]
    MissingSourceFile(String),

    #[error("missing metadata in crate: {0}")]
    MissingMetadata(String),

    #[error("resource not found")]
    ResourceNotFound(String),

    #[error("{}", unsupported_format_message(.krate, .version, *.format_version))]
    UnsupportedRustdocJsonVersion {
        krate: String,
        version: semver::Version,
        format_version: u32,
    },

    #[error("item not found: {0}")]
    ItemNotFound(String),

    #[error("{0} is not a module")]
    NotAModule(String),

    #[error(
        "{path} re-exports module {source_path} from crate {source_crate}{}; \
         list it there",
        source_version.as_ref().map(|v| format!(" {v}")).unwrap_or_default()
    )]
    ExternalModule {
        path: String,
        source_path: String,
        source_crate: String,
        source_version: Option<String>,
    },

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("i/o error: {0}")]
    Io(#[from] io::Error),

    #[error("other error: {0}")]
    Other(anyhow::Error),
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

    pub(crate) fn item_not_found<S, I>(path: I) -> Self
    where
        S: Into<String>,
        I: IntoIterator<Item = S>,
    {
        let path: Vec<_> = path.into_iter().map(Into::into).collect();
        Error::ItemNotFound(path.join("::"))
    }
}

impl From<Error> for ErrorData {
    fn from(value: Error) -> Self {
        match value {
            Error::VersionNotFound(_) => ErrorData::resource_not_found(value.to_string(), None),
            Error::MissingSourceFile(_) => ErrorData::resource_not_found(value.to_string(), None),
            Error::MissingMetadata(_) => ErrorData::resource_not_found(value.to_string(), None),
            Error::ResourceNotFound(_) => ErrorData::resource_not_found(value.to_string(), None),
            Error::ItemNotFound(_) | Error::NotAModule(_) | Error::ExternalModule { .. } => {
                ErrorData::resource_not_found(value.to_string(), None)
            }
            Error::UnsupportedRustdocJsonVersion { .. } => {
                ErrorData::resource_not_found(value.to_string(), None)
            }
            Error::Io(error) => ErrorData::internal_error(error.to_string(), None),
            Error::Http(error) => ErrorData::internal_error(error.to_string(), None),
            Error::Other(error) => ErrorData::internal_error(error.to_string(), None),
        }
    }
}

// for moka cache api
impl From<Arc<Error>> for Error {
    fn from(value: Arc<Error>) -> Self {
        match &*value {
            Error::VersionNotFound(url) => Self::VersionNotFound(url.clone()),
            Error::MissingSourceFile(filename) => Self::MissingSourceFile(filename.clone()),
            Error::MissingMetadata(metadata) => Self::MissingMetadata(metadata.clone()),
            Error::ResourceNotFound(name) => Self::ResourceNotFound(name.clone()),
            Error::ItemNotFound(path) => Self::ItemNotFound(path.clone()),
            Error::NotAModule(path) => Self::NotAModule(path.clone()),
            Error::ExternalModule {
                path,
                source_path,
                source_crate,
                source_version,
            } => Self::ExternalModule {
                path: path.clone(),
                source_path: source_path.clone(),
                source_crate: source_crate.clone(),
                source_version: source_version.clone(),
            },
            Error::UnsupportedRustdocJsonVersion {
                krate,
                version,
                format_version,
            } => Self::unsupported_format(krate, version, *format_version),
            // FIXME: how to keep the original error variant?
            Error::Http(error) => Self::Other(anyhow!(error.to_string())),
            Error::Io(error) => Self::Other(anyhow!(error.to_string())),
            Error::Other(error) => Self::Other(anyhow!(error.to_string())),
        }
    }
}

impl From<anyhow::Error> for Error {
    fn from(err: anyhow::Error) -> Self {
        match err.downcast::<Error>() {
            Ok(our_err) => our_err,
            Err(err) => Self::Other(err),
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
