//! What the bundled WebDAV destination confirms, and what it refuses to start (RD-1650-10).
//!
//! The whole adapter runs here, `put` and `verify` in the order an upload makes them, against a
//! server kept in memory that remembers what it was sent. A file counts as uploaded only when
//! the server names exactly its size: with `move` the local copy goes after that answer.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use rd_core::{AccountId, Failure};
use rd_extract::{StorageUpload, StorageUploader, UploadReport};
use rd_plugin_api::{ClientIdentity, HostHttpRequest, HostHttpResponse, ResolverHost};
use rd_plugin_ext::StorageDestinations;
use rd_plugin_host::{PluginManifest, PluginTypeRegistry, VerifiedPackage, artifact::component};

const WEBDAV: &str = include_str!("../../../../plugins/webdav-storage/manifest.toml");
const DESTINATION: &str = "https://cloud.example/dav/Downloads";

/// The largest file the plugin takes, as the manual names it: 60 MiB.
const LARGEST_FILE: u64 = 60 * 1024 * 1024;

/// What the server says about a file it was sent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Holds {
    #[default]
    Everything,
    /// It stored this many bytes at most and answered `201` all the same.
    AtMost(usize),
    /// It stored the file and answers the check without a length.
    WithoutALength,
}

/// A WebDAV server in memory.
#[derive(Default)]
struct Dav {
    holds: Holds,
    /// Stored lengths by address; the bytes themselves are not needed.
    lengths: Mutex<HashMap<String, usize>>,
    requests: Mutex<Vec<String>>,
    /// Requests that carried an `Authorization` header.
    signed: Mutex<Vec<String>>,
}

impl Dav {
    fn answer(&self, request: &HostHttpRequest) -> (u16, String) {
        let url = request.url.to_string();
        let mut lengths = self.lengths.lock().expect("lengths");
        match request.method.as_str() {
            "MKCOL" => (201, String::new()),
            "PUT" => {
                let kept = match self.holds {
                    Holds::AtMost(most) => request.body.len().min(most),
                    _ => request.body.len(),
                };
                lengths.insert(url, kept);
                (201, String::new())
            }
            "PROPFIND" => match lengths.get(&url) {
                None => (404, String::new()),
                Some(_) if self.holds == Holds::WithoutALength => (
                    207,
                    multistatus("<d:getcontentlength/>", "HTTP/1.1 404 Not Found"),
                ),
                Some(length) => (
                    207,
                    multistatus(
                        &format!("<d:getcontentlength>{length}</d:getcontentlength>"),
                        "HTTP/1.1 200 OK",
                    ),
                ),
            },
            _ => (405, String::new()),
        }
    }
}

fn multistatus(property: &str, status: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\"><d:response>\
         <d:href>/dav/stored</d:href><d:propstat><d:prop>{property}</d:prop>\
         <d:status>{status}</d:status></d:propstat></d:response></d:multistatus>"
    )
}

#[async_trait]
impl ResolverHost for Dav {
    async fn http_request(
        &self,
        _client: &ClientIdentity,
        request: HostHttpRequest,
    ) -> Result<HostHttpResponse, Failure> {
        let line = format!("{} {}", request.method, request.url);
        if request
            .headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("authorization"))
        {
            self.signed.lock().expect("signed").push(line.clone());
        }
        self.requests.lock().expect("requests").push(line);
        let (status, body) = self.answer(&request);
        Ok(HostHttpResponse {
            status,
            final_url: request.url,
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }

    async fn secret_available(&self, _account_id: AccountId, _reference: &str) -> bool {
        false
    }
}

/// Uploads `files` of `directory` without a login, as the post-processing step does.
async fn upload(server: &Arc<Dav>, directory: &Path, files: &[&str]) -> UploadReport {
    let manifest: PluginManifest = toml::from_str(WEBDAV).expect("bundled manifest");
    let id = manifest.id.to_string();
    let registry = PluginTypeRegistry::new(vec![VerifiedPackage {
        manifest,
        manifest_bytes: WEBDAV.as_bytes().to_vec(),
        component: component("rd-plugin-webdav-storage"),
        signature: None,
        locales: Vec::new(),
    }]);
    let destinations = StorageDestinations::from_registry(
        &registry,
        Some(Arc::clone(server) as Arc<dyn ResolverHost>),
    );
    let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
    destinations
        .upload(
            &id,
            StorageUpload {
                handle: "package-1",
                directory,
                files: &files,
                destination: DESTINATION,
                username: None,
                secret_ref: None,
                progress: Arc::new(|_, _| {}),
                bandwidth: rd_limits::ScopedLimiter::unlimited(),
            },
        )
        .await
        .expect("upload")
}

/// Whether the report names `code`, the stable code the interface translates.
fn names(report: &UploadReport, code: &str) -> bool {
    format!("{report:?}").contains(code)
}

fn sparse(path: &Path, bytes: u64) {
    std::fs::File::create(path)
        .and_then(|file| file.set_len(bytes))
        .expect("file");
}

#[tokio::test]
async fn an_empty_and_an_ordinary_file_are_confirmed_without_a_login() {
    let server = Arc::new(Dav::default());
    let package = tempfile::tempdir().expect("package");
    std::fs::write(package.path().join("empty.nfo"), b"").expect("write");
    std::fs::write(package.path().join("release.bin"), b"payload").expect("write");

    let report = upload(&server, package.path(), &["empty.nfo", "release.bin"]).await;

    assert_eq!(
        report,
        UploadReport::Verified {
            files: vec!["empty.nfo".to_owned(), "release.bin".to_owned()]
        }
    );
    // Without a stored login no request says anything about one, the check included.
    assert!(server.signed.lock().expect("signed").is_empty());
    assert_eq!(
        *server.requests.lock().expect("requests"),
        [
            "MKCOL https://cloud.example/dav/Downloads/package-1",
            "PUT https://cloud.example/dav/Downloads/package-1/empty.nfo",
            "PROPFIND https://cloud.example/dav/Downloads/package-1/empty.nfo",
            "MKCOL https://cloud.example/dav/Downloads/package-1",
            "PUT https://cloud.example/dav/Downloads/package-1/release.bin",
            "PROPFIND https://cloud.example/dav/Downloads/package-1/release.bin",
        ]
    );
}

#[tokio::test]
async fn a_server_that_holds_fewer_bytes_confirms_nothing() {
    let server = Arc::new(Dav {
        holds: Holds::AtMost(3),
        ..Dav::default()
    });
    let package = tempfile::tempdir().expect("package");
    std::fs::write(package.path().join("release.bin"), b"payload").expect("write");

    let report = upload(&server, package.path(), &["release.bin"]).await;

    assert!(names(&report, "webdav_storage.size_mismatch"), "{report:?}");
    assert!(package.path().join("release.bin").is_file());
}

#[tokio::test]
async fn a_server_that_names_no_size_confirms_nothing() {
    let server = Arc::new(Dav {
        holds: Holds::WithoutALength,
        ..Dav::default()
    });
    let package = tempfile::tempdir().expect("package");
    std::fs::write(package.path().join("release.bin"), b"payload").expect("write");

    let report = upload(&server, package.path(), &["release.bin"]).await;

    assert!(names(&report, "webdav_storage.size_unknown"), "{report:?}");
    assert!(package.path().join("release.bin").is_file());
}

#[tokio::test]
async fn a_file_above_the_limit_is_refused_before_anything_is_sent() {
    let server = Arc::new(Dav::default());
    let package = tempfile::tempdir().expect("package");
    sparse(&package.path().join("film.mkv"), LARGEST_FILE + 1);

    let report = upload(&server, package.path(), &["film.mkv"]).await;

    assert!(
        names(&report, "webdav_storage.file_too_large"),
        "{report:?}"
    );
    let requests = server.requests.lock().expect("requests").clone();
    assert!(requests.is_empty(), "{requests:?}");
    assert!(package.path().join("film.mkv").is_file());
}

/// The limit is what the plugin's memory really holds: a file of exactly that size goes up.
#[tokio::test]
async fn a_file_of_exactly_the_limit_is_uploaded_and_confirmed() {
    let server = Arc::new(Dav::default());
    let package = tempfile::tempdir().expect("package");
    sparse(&package.path().join("film.mkv"), LARGEST_FILE);

    let report = upload(&server, package.path(), &["film.mkv"]).await;

    assert_eq!(
        report,
        UploadReport::Verified {
            files: vec!["film.mkv".to_owned()]
        }
    );
    assert_eq!(
        server
            .lengths
            .lock()
            .expect("lengths")
            .values()
            .copied()
            .collect::<Vec<_>>(),
        [usize::try_from(LARGEST_FILE).expect("limit")]
    );
}

/// The destination confirms a file by its measured size, so one that cannot be measured is
/// reported, not taken for an empty one.
#[tokio::test]
async fn a_file_that_cannot_be_measured_is_not_an_empty_one() {
    let server = Arc::new(Dav::default());
    let package = tempfile::tempdir().expect("package");

    let report = upload(&server, package.path(), &["gone.bin"]).await;

    assert!(matches!(report, UploadReport::Failed { .. }), "{report:?}");
    assert!(server.requests.lock().expect("requests").is_empty());
}
