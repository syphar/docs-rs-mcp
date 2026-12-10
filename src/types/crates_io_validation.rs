//! Crate name validation, copied from docs.rs's `crates_io_validation`
//! (crates/lib/crates_io_validation, itself shared with crates.io). Only the
//! crate name rules are taken; feature and dependency names aren't needed here.

pub const MAX_NAME_LENGTH: usize = 64;

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidCrateName {
    #[error("the {what} name `{name}` is too long (max {MAX_NAME_LENGTH} characters)")]
    TooLong { what: String, name: String },
    #[error("{what} name cannot be empty")]
    Empty { what: String },
    #[error(
        "the name `{name}` cannot be used as a {what} name, \
        the name cannot start with a digit"
    )]
    StartWithDigit { what: String, name: String },
    #[error(
        "invalid character `{first_char}` in {what} name: `{name}`, \
        the first character must be an ASCII character"
    )]
    Start {
        first_char: char,
        what: String,
        name: String,
    },
    #[error(
        "invalid character `{ch}` in {what} name: `{name}`, \
        characters must be an ASCII alphanumeric characters, `-`, or `_`"
    )]
    Char {
        ch: char,
        what: String,
        name: String,
    },
}

// Validates the name is a valid crate name.
// This is also used for validating the name of dependencies.
// So the `for_what` parameter is used to indicate what the name is used for.
// It can be "crate" or "dependency".
pub fn validate_crate_name(for_what: &str, name: &str) -> Result<(), InvalidCrateName> {
    if name.chars().count() > MAX_NAME_LENGTH {
        return Err(InvalidCrateName::TooLong {
            what: for_what.into(),
            name: name.into(),
        });
    }
    validate_create_ident(for_what, name)
}

// Checks that the name is a valid crate name.
// 1. The name must be non-empty.
// 2. The first character must be an ASCII character.
// 3. The remaining characters must be ASCII alphanumerics or `-` or `_`.
// Note: This differs from `valid_dependency_name`, which allows `_` as the first character.
fn validate_create_ident(for_what: &str, name: &str) -> Result<(), InvalidCrateName> {
    if name.is_empty() {
        return Err(InvalidCrateName::Empty {
            what: for_what.into(),
        });
    }
    let mut chars = name.chars();
    if let Some(ch) = chars.next() {
        if ch.is_ascii_digit() {
            return Err(InvalidCrateName::StartWithDigit {
                what: for_what.into(),
                name: name.into(),
            });
        }
        if !ch.is_ascii_alphabetic() {
            return Err(InvalidCrateName::Start {
                first_char: ch,
                what: for_what.into(),
                name: name.into(),
            });
        }
    }

    for ch in chars {
        if !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            return Err(InvalidCrateName::Char {
                ch,
                what: for_what.into(),
                name: name.into(),
            });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_crate_name() {
        use super::{InvalidCrateName, MAX_NAME_LENGTH};

        assert!(validate_crate_name("crate", "foo").is_ok());
        assert_eq!(
            validate_crate_name("crate", "京"),
            Err(InvalidCrateName::Start {
                first_char: '京',
                what: "crate".into(),
                name: "京".into()
            })
        );
        assert_eq!(
            validate_crate_name("crate", ""),
            Err(InvalidCrateName::Empty {
                what: "crate".into()
            })
        );
        assert_eq!(
            validate_crate_name("crate", "💝"),
            Err(InvalidCrateName::Start {
                first_char: '💝',
                what: "crate".into(),
                name: "💝".into()
            })
        );
        assert!(validate_crate_name("crate", "foo_underscore").is_ok());
        assert!(validate_crate_name("crate", "foo-dash").is_ok());
        assert_eq!(
            validate_crate_name("crate", "foo+plus"),
            Err(InvalidCrateName::Char {
                ch: '+',
                what: "crate".into(),
                name: "foo+plus".into()
            })
        );
        assert_eq!(
            validate_crate_name("crate", "_foo"),
            Err(InvalidCrateName::Start {
                first_char: '_',
                what: "crate".into(),
                name: "_foo".into()
            })
        );
        assert_eq!(
            validate_crate_name("crate", "-foo"),
            Err(InvalidCrateName::Start {
                first_char: '-',
                what: "crate".into(),
                name: "-foo".into()
            })
        );
        assert_eq!(
            validate_crate_name("crate", "123"),
            Err(InvalidCrateName::StartWithDigit {
                what: "crate".into(),
                name: "123".into()
            })
        );
        assert_eq!(
            validate_crate_name("crate", "o".repeat(MAX_NAME_LENGTH + 1).as_str()),
            Err(InvalidCrateName::TooLong {
                what: "crate".into(),
                name: "o".repeat(MAX_NAME_LENGTH + 1).as_str().into()
            })
        );
    }
}
