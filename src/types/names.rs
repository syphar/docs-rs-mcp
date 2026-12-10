//! Crate names and target triples from tool arguments. Both end up in cache
//! paths and docs.rs URLs, so they are validated when deserialized.

use crate::types::crates_io_validation::validate_crate_name;
use regex::Regex;
use rmcp::schemars::{self, JsonSchema};
use std::{fmt, ops::Deref, str::FromStr, sync::LazyLock};

/// A crate name that follows crates.io's rules.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, JsonSchema)]
#[serde(transparent)]
#[schemars(transparent)]
pub(crate) struct CrateName(String);

impl FromStr for CrateName {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        validate_crate_name("crate", name).map_err(|err| err.to_string())?;
        Ok(Self(name.to_owned()))
    }
}

/// A target triple like `x86_64-unknown-linux-gnu`: lowercase dash-separated
/// parts, no dots or slashes.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, JsonSchema)]
#[serde(transparent)]
#[schemars(transparent)]
pub(crate) struct Target(String);

static TARGET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9_]+(-[a-z0-9_]+){1,4}$").expect("valid regex"));

impl FromStr for Target {
    type Err = String;

    fn from_str(target: &str) -> Result<Self, Self::Err> {
        if !TARGET.is_match(target) {
            return Err(format!("invalid target triple `{target}`"));
        }
        Ok(Self(target.to_owned()))
    }
}

macro_rules! string_newtype {
    ($($ty:ident),*) => {$(
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }

        impl Deref for $ty {
            type Target = str;

            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    )*};
}

string_newtype!(CrateName, Target);

#[cfg(test)]
mod tests {
    use super::*;
    use test_case::test_case;

    #[test_case("x86_64-unknown-linux-gnu")]
    #[test_case("aarch64-apple-darwin")]
    #[test_case("x86_64-pc-windows-msvc")]
    #[test_case("wasm32-unknown-unknown")]
    #[test_case("thumbv7em-none-eabihf")]
    #[test_case("aarch64-unknown-linux-gnu_ilp32")]
    fn accepts_targets(target: &str) {
        assert!(target.parse::<Target>().is_ok());
    }

    #[test_case(""; "empty")]
    #[test_case("x86_64"; "single part")]
    #[test_case("../../etc"; "traversal")]
    #[test_case("x86_64-unknown-linux-gnu/../x"; "slash")]
    #[test_case("x86_64-unknown-linux-gnu?x=1"; "query")]
    #[test_case("X86_64-Unknown-Linux-Gnu"; "uppercase")]
    fn rejects_targets(target: &str) {
        assert!(target.parse::<Target>().is_err());
    }

    #[test_case("../.."; "traversal")]
    #[test_case("äb"; "non ascii")]
    #[test_case("axum/x"; "slash")]
    fn rejects_crate_names(name: &str) {
        assert!(serde_json::from_value::<CrateName>(name.into()).is_err());
    }

    #[test]
    fn accepts_crate_names() {
        let name: CrateName = serde_json::from_value("rmcp-macros".into()).unwrap();
        assert_eq!(&*name, "rmcp-macros");
    }
}
