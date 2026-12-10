//! A package's name and archive password, checked the same way wherever a package gets one
//! (RD-1560-09): renaming a queued or a LinkGrabber package, and naming one on creation.

use super::{TextLimit, optional_text, required_text};
use crate::ApiError;

/// The longest package name, in characters: the label and the folder it names.
pub const MAX_PACKAGE_NAME_CHARS: usize = 200;

/// The longest archive password, in characters.
pub const MAX_PACKAGE_PASSWORD_CHARS: usize = 1024;

/// A package name, trimmed, or `400 package.name_length` (with `max`) when it is blank or longer
/// than [`MAX_PACKAGE_NAME_CHARS`].
///
/// The one check for every way a package gets a name (RD-1560-09): renaming a queued or a
/// LinkGrabber package, and naming one on creation -- a direct download, a LinkGrabber hand-over,
/// and the MCP tools that reach both.
///
/// # Errors
///
/// `400 package.name_length` with the `max` parameter.
pub fn package_name(value: &str) -> Result<String, ApiError> {
    required_text(
        value,
        TextLimit::Chars(MAX_PACKAGE_NAME_CHARS),
        "package.name_length",
        "Package name must be between 1 and 200 characters",
    )
}

/// An archive password, trimmed, or `400 package.password_length` (with `max`) when it is blank,
/// longer than [`MAX_PACKAGE_PASSWORD_CHARS`] or spans more than one line -- a line break would
/// split it into two entries of the password list it ends up in.
///
/// # Errors
///
/// `400 package.password_length` with the `max` parameter.
pub fn package_password(value: &str) -> Result<String, ApiError> {
    if value.trim().contains(['\n', '\r']) {
        return Err(ApiError::bad_request(
            "package.password_length",
            "Archive password must be between 1 and 1024 characters",
        )
        .with_param("max", MAX_PACKAGE_PASSWORD_CHARS));
    }
    required_text(
        value,
        TextLimit::Chars(MAX_PACKAGE_PASSWORD_CHARS),
        "package.password_length",
        "Archive password must be between 1 and 1024 characters",
    )
}

/// A package name a creating request may state: absent or blank is no name (the service derives
/// one), anything else goes through [`package_name`].
///
/// # Errors
///
/// As [`package_name`].
pub fn stated_package_name(value: Option<String>) -> Result<Option<String>, ApiError> {
    optional_text(value)
        .map(|name| package_name(&name))
        .transpose()
}

/// An archive password a creating request may state: absent or blank is none, anything else goes
/// through [`package_password`].
///
/// # Errors
///
/// As [`package_password`].
pub fn stated_package_password(value: Option<String>) -> Result<Option<String>, ApiError> {
    optional_text(value)
        .map(|password| package_password(&password))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(result: Result<impl std::fmt::Debug, ApiError>) -> Option<String> {
        result.err().map(|error| error.code().to_owned())
    }

    #[test]
    fn a_name_is_trimmed_and_bounded_by_characters() {
        assert_eq!(package_name("  Show  ").ok().as_deref(), Some("Show"));
        assert!(package_name(&"\u{e4}".repeat(MAX_PACKAGE_NAME_CHARS)).is_ok());
        let long = package_name(&"a".repeat(MAX_PACKAGE_NAME_CHARS + 1));
        let message = long.err().map(ApiError::into_message);
        assert_eq!(
            message.as_ref().map(|message| message.code.as_str()),
            Some("package.name_length")
        );
        assert_eq!(
            message.and_then(|message| message.params.get("max").cloned()),
            Some("200".to_owned())
        );
        assert_eq!(
            code(package_name("   ")),
            Some("package.name_length".to_owned())
        );
    }

    #[test]
    fn a_password_is_one_line_of_at_most_1024_characters() {
        assert_eq!(package_password(" secret ").ok().as_deref(), Some("secret"));
        for refused in [
            "a".repeat(MAX_PACKAGE_PASSWORD_CHARS + 1),
            "two\nlines".to_owned(),
            "carriage\rreturn".to_owned(),
            " ".to_owned(),
        ] {
            assert_eq!(
                code(package_password(&refused)),
                Some("package.password_length".to_owned()),
                "{refused:?}"
            );
        }
    }

    /// On creation, no name and a blank one are the same: the service derives one.
    #[test]
    fn a_stated_value_may_be_absent_or_blank_but_not_too_long() {
        assert_eq!(stated_package_name(None).ok(), Some(None));
        assert_eq!(stated_package_name(Some("  ".to_owned())).ok(), Some(None));
        assert_eq!(
            code(stated_package_name(Some("a".repeat(201)))),
            Some("package.name_length".to_owned())
        );
        assert_eq!(
            stated_package_password(Some(String::new())).ok(),
            Some(None)
        );
        assert_eq!(
            code(stated_package_password(Some("x".repeat(1025)))),
            Some("package.password_length".to_owned())
        );
    }
}
