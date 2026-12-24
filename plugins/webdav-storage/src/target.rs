//! Building the addresses one upload needs.
//!
//! Three of them: the collection the package goes into, the file inside it, and the same file
//! again for the verification `PROPFIND`. They are built here rather than inline so the
//! percent-encoding and the slash handling have somewhere to be tested.

/// Path segments are percent-encoded with RFC 3986's unreserved set as the allowlist
/// (`plugin_common::percent_encode`): a file name comes from a release somebody else made, and
/// guessing which characters a given server tolerates is how an upload ends up at an address
/// nobody meant.
use plugin_common::percent_encode as encode_segment;

/// The collection this package writes into: the configured destination plus the package name.
#[must_use]
pub fn collection(destination: &str, package: &str) -> String {
    format!(
        "{}/{}",
        destination.trim_end_matches('/'),
        encode_segment(package)
    )
}

/// A file name's path segments, each encoded on its own so the separators survive and nothing
/// else does. A file name carries a directory part when the package has subfolders.
fn segments(file_name: &str) -> Vec<String> {
    file_name
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
        .map(encode_segment)
        .collect()
}

/// The address of one file inside the collection.
#[must_use]
pub fn file_url(collection: &str, file_name: &str) -> String {
    let path = segments(file_name).join("/");
    format!("{}/{path}", collection.trim_end_matches('/'))
}

/// The collections a file's folders need, outermost first: `Film/Extras/a.bin` needs
/// `<collection>/Film` and then `<collection>/Film/Extras`, because a `PUT` below a collection
/// that does not exist is a 409 on every server (RD-170-16).
#[must_use]
pub fn folder_collections(collection: &str, file_name: &str) -> Vec<String> {
    let segments = segments(file_name);
    let base = collection.trim_end_matches('/');
    (1..segments.len())
        .map(|depth| format!("{base}/{}", segments[..depth].join("/")))
        .collect()
}

/// The largest file this plugin takes: 60 MiB.
///
/// A file is held whole in the plugin's memory until it is sent, and that memory is the 64 MiB
/// an invocation gets when its manifest names no other limit. What is left covers the stack
/// (1 MiB), the slice being read (512 KiB) and the server's answers (1 MiB at most by the
/// manifest). A larger file has to be refused here: the memory running out ends the invocation
/// without a word the person could act on.
pub const MAX_FILE_BYTES: u64 = 60 * 1024 * 1024;

/// [`MAX_FILE_BYTES`] as the message names it.
pub const MAX_FILE_MIB: u64 = MAX_FILE_BYTES / (1024 * 1024);

/// What `put` hands to `verify` about one uploaded file.
///
/// `verify` is given one text and nothing else, so everything the check needs travels in it:
/// the address, the size the file has to have there, and whether the destination has a login.
/// They ride in the address's fragment, which no request ever sends. An address built here has
/// no `#` of its own in the package or the file name: both are percent-encoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Uploaded<'a> {
    pub url: &'a str,
    /// The size the server has to name; `None` for an identity this version did not write.
    pub size: Option<u64>,
    /// Whether a login is stored for the destination. Not which one.
    pub login: bool,
}

impl Uploaded<'_> {
    /// The remote identity of this file.
    #[must_use]
    pub fn to_remote_id(self) -> String {
        let size = self.size.map(|size| size.to_string()).unwrap_or_default();
        format!("{}#size={size}&login={}", self.url, u8::from(self.login))
    }
}

/// Reads a remote identity back.
#[must_use]
pub fn uploaded(remote_id: &str) -> Uploaded<'_> {
    let (url, details) = remote_id.rsplit_once('#').unwrap_or((remote_id, ""));
    let value = |name: &str| {
        details
            .split('&')
            .filter_map(|detail| detail.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    };
    Uploaded {
        url,
        size: value("size").and_then(|size| size.parse().ok()),
        login: value("login") == Some("1"),
    }
}

/// The `PROPFIND` body that asks only for a file's length.
///
/// Depth 0 and one property: a listing of the whole collection would be a larger answer for
/// no more information, and the response budget is not generous.
pub const PROPFIND_BODY: &str = concat!(
    r#"<?xml version="1.0" encoding="utf-8"?>"#,
    r#"<d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/></d:prop></d:propfind>"#
);

/// The content length a `PROPFIND` response reports, if it reports one.
#[must_use]
pub fn content_length(body: &str) -> Option<u64> {
    let start = body.find("getcontentlength")?;
    let rest = &body[start..];
    let open = rest.find('>')? + 1;
    let close = rest[open..].find('<')? + open;
    rest[open..close].trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{Uploaded, collection, content_length, file_url, folder_collections, uploaded};

    #[test]
    fn what_the_check_needs_survives_the_remote_identity() {
        let collection = collection("https://cloud.example/dav", "Set #1");
        let url = file_url(&collection, "a#size=9&login=1.bin");
        for (size, login) in [(Some(0), false), (Some(14_471_447), true)] {
            let file = Uploaded {
                url: &url,
                size,
                login,
            };
            let remote_id = file.to_remote_id();
            assert_eq!(uploaded(&remote_id), file);
        }
        // An address alone names no size, so nothing can be confirmed by it.
        assert_eq!(
            uploaded("https://cloud.example/dav/a.bin"),
            Uploaded {
                url: "https://cloud.example/dav/a.bin",
                size: None,
                login: false,
            }
        );
    }

    #[test]
    fn a_package_gets_its_own_collection() {
        assert_eq!(
            collection("https://cloud.example/dav/files/me/Downloads", "My Release"),
            "https://cloud.example/dav/files/me/Downloads/My%20Release"
        );
        // A trailing slash on the configured address changes nothing.
        assert_eq!(
            collection("https://cloud.example/dav/", "Set"),
            "https://cloud.example/dav/Set"
        );
    }

    #[test]
    fn a_file_name_is_encoded_but_its_folders_survive() {
        assert_eq!(
            file_url("https://cloud.example/dav/Set", "sub dir/a&b.bin"),
            "https://cloud.example/dav/Set/sub%20dir/a%26b.bin"
        );
    }

    #[test]
    fn a_file_in_folders_needs_each_folder_as_a_collection_first() {
        assert_eq!(
            folder_collections("https://cloud.example/dav/Set", "Film/Extra Bits/a.bin"),
            [
                "https://cloud.example/dav/Set/Film",
                "https://cloud.example/dav/Set/Film/Extra%20Bits"
            ]
        );
        // A file at the top needs nothing beyond the package's own collection.
        assert!(folder_collections("https://cloud.example/dav/Set", "a.bin").is_empty());
    }

    #[test]
    fn a_traversal_attempt_in_a_name_goes_nowhere() {
        // The host offers only files it listed, so this should never arrive — which is
        // exactly why it is worth being sure it would go nowhere if it did.
        assert_eq!(
            file_url("https://cloud.example/dav/Set", "../../etc/passwd"),
            "https://cloud.example/dav/Set/etc/passwd"
        );
    }

    #[test]
    fn the_length_is_read_out_of_a_propfind_answer() {
        let body = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response>
            <d:href>/dav/Set/a.bin</d:href><d:propstat><d:prop>
            <d:getcontentlength>14471447</d:getcontentlength>
            </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(content_length(body), Some(14_471_447));
        assert_eq!(content_length("<d:multistatus/>"), None);
        // An empty file has a length, and a server that does not know one says so.
        assert_eq!(
            content_length("<d:getcontentlength>0</d:getcontentlength>"),
            Some(0)
        );
        assert_eq!(
            content_length("<d:prop><d:getcontentlength/></d:prop><d:status>404</d:status>"),
            None
        );
    }
}
