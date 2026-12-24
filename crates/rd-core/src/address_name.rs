//! Names that are a piece of a download address (RD-1650-28).
//!
//! A link nobody has resolved yet is called after the last part of its address. When that part is
//! shaped like a file name the shortened address shows it too; when it is an id or a token, the
//! name says what the shortened address leaves out. Whoever is told addresses shortened is then
//! told the host instead of the name.
//!
//! Compared decoded, without case and by letters and digits alone, because the name rules of a
//! category may have turned a separator into another one.

use std::collections::HashMap;

use percent_encoding::percent_decode_str;
use url::Url;

use crate::short_address::is_file_name;

/// The names that are pieces of addresses, by what carries the name: a row's id, or any key the
/// caller chooses.
#[derive(Clone, Debug, Default)]
pub struct AddressNames {
    /// Key to folded piece to host.
    pieces: HashMap<String, HashMap<String, String>>,
    /// A row to the one it belongs to, whose addresses speak for its names as well.
    parents: HashMap<String, String>,
}

impl AddressNames {
    /// The names one or more addresses give, for a row that carries them itself.
    #[must_use]
    pub fn of<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Self {
        let mut names = Self::default();
        for address in addresses {
            names.learn("", address);
        }
        names
    }

    /// Notes that what `key` stands for has this address.
    pub fn learn(&mut self, key: &str, address: &str) {
        let Some((pieces, host)) = pieces_of(address) else {
            return;
        };
        let known = self.pieces.entry(key.to_owned()).or_default();
        for piece in pieces {
            known.insert(piece, host.clone());
        }
    }

    /// Notes that `key` belongs to `parent`, as a file belongs to its package.
    pub fn belongs(&mut self, key: &str, parent: &str) {
        self.parents.insert(key.to_owned(), parent.to_owned());
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The host told instead of `name`, when `name` is a piece of an address of `key`.
    #[must_use]
    pub fn host_for(&self, key: &str, name: &str) -> Option<&str> {
        if self.is_empty() {
            return None;
        }
        let piece = fold(name);
        let of = |key: &str| self.pieces.get(key)?.get(&piece).map(String::as_str);
        of(key).or_else(|| of(self.parents.get(key)?))
    }

    /// `path` with each folder that is such a piece named after the host, `None` when none is: a
    /// package's folder is called after the package.
    #[must_use]
    pub fn path_for(&self, key: &str, path: &str) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut changed = false;
        let mut told = String::with_capacity(path.len());
        for part in path.split_inclusive(['/', '\\']) {
            let folder = part.trim_end_matches(['/', '\\']);
            if let Some(host) = self.host_for(key, folder) {
                changed = true;
                told.push_str(host);
                told.push_str(&part[folder.len()..]);
            } else {
                told.push_str(part);
            }
        }
        changed.then_some(told)
    }
}

/// The folded pieces of an address a name may have been taken from and the host that stands in
/// for them; `None` when the shortened address shows the last part itself.
fn pieces_of(address: &str) -> Option<(Vec<String>, String)> {
    let url = Url::parse(address).ok()?;
    // An imported NZB's address names rows of the own database, nothing on the network.
    if matches!(url.scheme(), "nzb" | "magnet") {
        return None;
    }
    let host = url.host_str().filter(|host| !host.is_empty())?;
    let segment = url.path().rsplit('/').find(|part| !part.is_empty())?;
    let whole = percent_decode_str(segment).decode_utf8_lossy();
    let bare = segment.split(';').next().unwrap_or_default();
    let bare = percent_decode_str(bare).decode_utf8_lossy();
    if is_file_name(&bare) {
        return None;
    }
    let stem = bare.rsplit_once('.').map_or("", |(stem, _)| stem);
    let mut pieces: Vec<String> = [&*whole, &*bare, stem]
        .into_iter()
        .map(fold)
        .filter(|piece| !piece.is_empty())
        .collect();
    pieces.dedup();
    (!pieces.is_empty()).then(|| (pieces, host.to_owned()))
}

/// The letters and digits of a name, lower case.
fn fold(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::AddressNames;

    #[test]
    fn a_name_that_is_only_a_piece_of_the_address_gives_way_to_the_host() {
        for (address, name) in [
            ("https://hoster.test/file/Ab12-Cd34", "Ab12-Cd34"),
            ("https://hoster.test/file/Ab12-Cd34/", "ab12.cd34"),
            ("https://hoster.test/Ab12Cd34.html", "ab12cd34"),
            ("https://hoster.test/Ab12Cd34.html", "Ab12Cd34.html"),
            ("https://hoster.test/get/a%20b%3Dc", "A B=c"),
            ("https://hoster.test/get/Ab12;id=9", "Ab12"),
            ("https://hoster.test/get/Ab12.1766500000", "Ab12.1766500000"),
        ] {
            let names = AddressNames::of([address]);
            assert_eq!(names.host_for("", name), Some("hoster.test"), "{address}");
        }
        for (address, name) in [
            ("https://hoster.test/file/Ab12", "Holiday"),
            ("https://hoster.test/file/Movie.mkv", "Movie.mkv"),
            ("https://hoster.test/file/Movie.mkv", "Movie"),
            ("https://hoster.test/Movie.mkv.html", "Movie.mkv"),
            ("https://hoster.test/", ""),
            ("magnet:?dn=Movie", "Movie"),
            ("nzb://import/Ab12", "Ab12"),
        ] {
            assert_eq!(
                AddressNames::of([address]).host_for("", name),
                None,
                "{address}"
            );
        }
    }

    #[test]
    fn a_row_answers_for_its_own_names_and_its_package_s() {
        let mut names = AddressNames::default();
        names.learn("file", "https://one.test/Ab12");
        names.learn("package", "https://two.test/Cd34");
        names.belongs("file", "package");
        assert_eq!(names.host_for("file", "ab12"), Some("one.test"));
        assert_eq!(names.host_for("file", "cd34"), Some("two.test"));
        assert_eq!(names.host_for("package", "ab12"), None);
        assert_eq!(names.host_for("other", "ab12"), None);
        assert_eq!(
            names.path_for("package", "/srv/Cd34/a.bin").as_deref(),
            Some("/srv/two.test/a.bin")
        );
        assert_eq!(names.path_for("package", "/srv/Holiday"), None);
    }
}
