//! Names that carry an archive password as a `{{password}}` marker, taken apart before they are
//! stored (RD-1640-03): the name goes into the row, the password to the package.

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::{package_name_from_file_name, strip_password_marker};

/// What a file whose name was nothing but a marker is called, before its extensions.
const NAMELESS_FILE: &str = "download";

/// A package name without its marker, and the password the marker carried.
///
/// `None` as the name when nothing but the marker (and file extensions) was there, so the caller
/// falls back to what it would have used without a name. A name without a marker comes back
/// unchanged.
#[must_use]
pub fn split_package_name(name: &str) -> (Option<String>, Option<String>) {
    let (clean, password) = strip_password_marker(name);
    if password.is_none() {
        return (Some(clean), None);
    }
    // `{{password}}.nzb` leaves `.nzb`, which names nothing; a stem in front makes the
    // extension rule see it as one.
    let rest = package_name_from_file_name(&format!("x{clean}"));
    let rest = rest.strip_prefix('x').unwrap_or_default();
    let usable = if clean.starts_with('.') { rest } else { &clean };
    let usable = usable.trim_start_matches(['.', ' ']).trim();
    ((!usable.is_empty()).then(|| usable.to_owned()), password)
}

/// A file name without its marker, and the password the marker carried. The extensions stay, so
/// the volumes of a set keep belonging together; a name that was nothing else becomes
/// `download` with them.
#[must_use]
pub fn split_file_name(name: &str) -> (String, Option<String>) {
    let (clean, password) = strip_password_marker(name);
    if password.is_some() && (clean.is_empty() || clean.starts_with('.')) {
        return (format!("{NAMELESS_FILE}{clean}"), password);
    }
    (clean, password)
}

/// `change` applied to the name around its marker, the marker itself kept as it was written and
/// where it was, before the extensions: for a name that is cleaned or cut before it is taken
/// apart, which would otherwise alter the password in it.
#[must_use]
pub fn change_around_marker(name: &str, change: impl FnOnce(&str) -> String) -> String {
    let (clean, password) = strip_password_marker(name);
    match password {
        Some(password) => {
            let changed = change(&clean);
            let behind = name
                .rfind("}}")
                .map_or("", |end| name[end + 2..].trim_end());
            let (front, behind) = match changed.strip_suffix(behind) {
                Some(front) => (front, behind),
                None => (changed.as_str(), ""),
            };
            format!("{front}{{{{{password}}}}}{behind}")
        }
        None => change(name),
    }
}

/// A magnet address whose display name (`dn`) carries a marker, with the marker taken out, and
/// the password. `None` for every other address: only a magnet's `dn` is a name and no part of
/// what the address points at.
#[must_use]
pub fn split_magnet_name(address: &str) -> Option<(String, String)> {
    let (scheme, query) = address.split_once('?')?;
    if !scheme.eq_ignore_ascii_case("magnet:") {
        return None;
    }
    let mut password = None;
    let parts: Vec<String> = query
        .split('&')
        .map(|part| {
            let Some(value) = part.strip_prefix("dn=") else {
                return part.to_owned();
            };
            let spaced = value.replace('+', " ");
            let (name, found) =
                split_package_name(&percent_decode_str(&spaced).decode_utf8_lossy());
            if found.is_none() {
                return part.to_owned();
            }
            password = found;
            let name = name.unwrap_or_default();
            format!("dn={}", utf8_percent_encode(&name, NON_ALPHANUMERIC))
        })
        .collect();
    password.map(|password| (format!("{scheme}?{}", parts.join("&")), password))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(value: &str) -> Option<String> {
        Some(value.to_owned())
    }

    #[test]
    fn a_package_name_gives_up_its_marker() {
        for (name, clean) in [
            ("Release{{s3cret}}", some("Release")),
            ("Release {{s3cret}} 2026", some("Release  2026")),
            ("{{s3cret}}", None),
            (" {{s3cret}} ", None),
            ("{{s3cret}}.nzb", None),
            ("{{s3cret}}.Release", some("Release")),
        ] {
            assert_eq!(split_package_name(name), (clean, some("s3cret")), "{name}");
        }
        for name in ["Release", " Release ", "Release{{}}", ".hidden", ""] {
            assert_eq!(split_package_name(name), (some(name), None), "{name:?}");
        }
    }

    #[test]
    fn a_file_name_keeps_its_extensions() {
        for (name, clean) in [
            ("Movie{{s3cret}}.part1.rar", "Movie.part1.rar"),
            ("{{s3cret}}.part1.rar", "download.part1.rar"),
            ("{{s3cret}}", "download"),
        ] {
            let expected = (clean.to_owned(), some("s3cret"));
            assert_eq!(split_file_name(name), expected, "{name}");
        }
        assert_eq!(split_file_name(".rar"), (".rar".to_owned(), None));
    }

    #[test]
    fn a_change_leaves_the_password_as_written() {
        let changed = change_around_marker("a:b{{c:d}}.rar", crate::sanitize_file_name);
        assert_eq!(
            split_file_name(&changed),
            ("a_b.rar".to_owned(), some("c:d"))
        );
        assert_eq!(
            change_around_marker("a:b", crate::sanitize_file_name),
            "a_b"
        );
        // The marker stays where it was, before the extension the name is recognised by.
        assert_eq!(changed, "a_b{{c:d}}.rar");
        let cut = change_around_marker("Release{{x}}.nzb", |name| name.chars().take(4).collect());
        assert_eq!(cut, "Rele{{x}}");
    }

    #[test]
    fn a_magnet_loses_the_marker_and_nothing_else() {
        let address =
            "magnet:?xt=urn:btih:abc&dn=My+Release%7B%7Bs3%2Bcret%7D%7D&tr=http%3A%2F%2Ft";
        assert_eq!(
            split_magnet_name(address),
            Some((
                "magnet:?xt=urn:btih:abc&dn=My%20Release&tr=http%3A%2F%2Ft".to_owned(),
                "s3+cret".to_owned()
            ))
        );
        for untouched in [
            "magnet:?xt=urn:btih:abc&dn=My+Release",
            "https://host.test/a?dn=x%7B%7By%7D%7D",
        ] {
            assert_eq!(split_magnet_name(untouched), None, "{untouched}");
        }
    }
}
