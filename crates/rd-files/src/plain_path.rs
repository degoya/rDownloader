//! The traversal refusal for names and paths that come from outside — a torrent's file list,
//! a runner's reported name (RD-1540-05). The torrent engine, the qBittorrent adapter and the
//! queue's payload each had a copy of it (RD-1560-32).

use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

/// Whether `name` is exactly one plain path component: no separator, no `.` or `..`, no root
/// and no drive.
#[must_use]
pub fn plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(part)), None) if part == OsStr::new(name)
    )
}

/// Joins path components that are each one [`plain_name`]; `None` for an empty list or
/// anything else, so the path never leaves the folder it is joined to.
#[must_use]
pub fn relative_path(components: &[String]) -> Option<PathBuf> {
    if components.is_empty() || !components.iter().all(|component| plain_name(component)) {
        return None;
    }
    Some(components.iter().collect())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{plain_name, relative_path};

    #[test]
    fn only_plain_names_make_a_path_inside_the_folder() {
        let path = |parts: &[&str]| {
            relative_path(
                &parts
                    .iter()
                    .map(|part| (*part).to_owned())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(path(&["a.bin"]), Some(PathBuf::from("a.bin")));
        assert_eq!(
            path(&["sub", "b.bin"]),
            Some(Path::new("sub").join("b.bin"))
        );
        for unsafe_path in [
            &[][..],
            &[""][..],
            &[".."][..],
            &["sub", "..", "b.bin"][..],
            &["."][..],
            &["sub/b.bin"][..],
            &["/etc"][..],
            &["a/."][..],
            &["a/"][..],
        ] {
            assert_eq!(path(unsafe_path), None, "{unsafe_path:?}");
        }
    }

    #[test]
    fn a_plain_name_is_one_component_and_nothing_else() {
        for name in ["file.bin", "Show S01E01.mkv", ".hidden"] {
            assert!(plain_name(name), "{name}");
        }
        for name in [
            "../x", "/abs/x", "a/b", "..", ".", "", "sub/../x", "a/.", "a/",
        ] {
            assert!(!plain_name(name), "{name}");
        }
    }
}
