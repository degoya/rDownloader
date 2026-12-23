//! A name no longer carries the archive password (RD-1640-03): typed into a new package, a rename
//! or a file's name, the `{{password}}` marker is taken off, and the package has the password.

use crate::{
    archive_password_scope::{QUEUE_BEARER, reads_without},
    common,
};

use axum::http::StatusCode;
use common::{API_BEARER, Harness, Options, patch_with_bearer, post_with_bearer};
use serde_json::{Value, json};

/// Part of every password used here, so one search finds any of them.
const SECRET: &str = "rd1640-in-the-name";

fn marked(name: &str, which: &str) -> String {
    format!("{name}{{{{{SECRET}-{which}}}}}")
}

struct Named {
    harness: Harness,
    package: String,
    download: String,
}

impl Named {
    /// A paused direct download whose package and file both carry a marker.
    async fn create(directory: &std::path::Path) -> Self {
        let options = Options::default()
            .login()
            .parked()
            .token(QUEUE_BEARER, "api:queue");
        let harness = common::harness(directory, options).await;
        let request = json!({
            "url": "https://files.example.test/1",
            "package_name": marked("Direct", "new"),
            "file_name": format!("{}.rar", marked("Movie", "file")),
            "paused": true,
        });
        let uri = "/api/v1/downloads";
        let (status, file) = post_with_bearer(&harness.router, uri, API_BEARER, request).await;
        assert!(status.is_success(), "{file}");
        assert_eq!(file["file_name"], "Movie.rar", "{file}");
        Self {
            package: file["package_id"].as_str().expect("package").to_owned(),
            download: file["id"].as_str().expect("id").to_owned(),
            harness,
        }
    }

    /// The package is called `name`, has the password ending in `which`, and no answer to a
    /// reading token carries one.
    async fn holds(&self, name: &str, which: &str) -> Value {
        let router = &self.harness.router;
        let uri = format!("/api/v1/packages/{}", self.package);
        let (status, package) = common::get_with_bearer(router, &uri, QUEUE_BEARER).await;
        assert_eq!(status, StatusCode::OK, "{package}");
        assert_eq!(package["name"], name, "{package}");
        assert_eq!(
            package["password"],
            format!("{SECRET}-{which}"),
            "{package}"
        );
        let answered = reads_without(router, &self.package, &self.download, name, SECRET).await;
        for path in [
            "/api/v1/packages",
            "/api/v1/downloads",
            "/api/v1/queue/search",
        ] {
            assert!(answered.contains(&path), "{path} did not answer");
        }
        package
    }

    async fn change(&self, change: Value) {
        let uri = format!("/api/v1/packages/{}", self.package);
        let router = &self.harness.router;
        let (status, answer) = patch_with_bearer(router, &uri, API_BEARER, change).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
}

fn folder(package: &Value) -> Option<&str> {
    let destination = package["destination"].as_str()?;
    std::path::Path::new(destination).file_name()?.to_str()
}

#[tokio::test]
async fn a_new_download_and_its_renames_keep_no_password_in_a_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let named = Named::create(directory.path()).await;
    let package = named.holds("Direct", "new").await;
    assert_eq!(folder(&package), Some("Direct"));

    named
        .change(json!({ "name": marked("Label", "label") }))
        .await;
    named.holds("Label", "label").await;
    // A password given in the same request wins over the name's.
    let both = json!({
        "name": marked("Label", "lost"),
        "password": format!("{SECRET}-given"),
    });
    named.change(both).await;
    named.holds("Label", "given").await;

    let router = &named.harness.router;
    let uri = format!("/api/v1/downloads/{}", named.download);
    let change = json!({ "file_name": format!("{}.rar", marked("Other", "unused")) });
    let (status, file) = patch_with_bearer(router, &uri, API_BEARER, change).await;
    assert_eq!(status, StatusCode::OK, "{file}");
    assert_eq!(file["file_name"], "Other.rar", "{file}");
    named.holds("Label", "given").await;
}

#[tokio::test]
async fn a_renamed_folder_keeps_no_password_in_its_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let named = Named::create(directory.path()).await;
    let uri = format!("/api/v1/packages/{}/folder", named.package);
    for (name, which) in [
        (marked("Moved", "moved"), "moved"),
        (marked("", "only"), "only"),
    ] {
        let request = json!({ "name": name });
        let router = &named.harness.router;
        let (status, answer) = post_with_bearer(router, &uri, API_BEARER, request).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        // The second name is nothing but a marker: the folder keeps the name it has.
        let package = named.holds("Moved", which).await;
        assert_eq!(folder(&package), Some("Moved"), "{package}");
    }
}
