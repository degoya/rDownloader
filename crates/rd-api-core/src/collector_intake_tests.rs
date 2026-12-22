//! RD-1620-18: what an address keeps of its login when the link is stored.

use url::Url;

use super::{DeclaredLink, adopt_remote_credentials, declared_addresses};

fn url(address: &str) -> Url {
    address.parse().expect("address")
}

fn declared(address: &str) -> DeclaredLink {
    DeclaredLink {
        url: url(address),
        media_type: None,
        name: None,
        password: None,
        attributes: std::collections::BTreeMap::new(),
    }
}

#[tokio::test]
async fn a_pasted_webdav_link_is_stored_without_its_login() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("intake.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
        .await
        .expect("secrets");
    let mut urls: Vec<Url> = ["webdavs", "webdav", "davs", "dav"]
        .iter()
        .map(|scheme| {
            url(&format!(
                "{scheme}://ann:INVENTED1@cloud.example/share/a.bin"
            ))
        })
        .collect();
    // Here the login is part of the request, so it stays with the link.
    urls.push(url("https://ann:INVENTED1@files.example/a.bin"));

    adopt_remote_credentials(&database, &secrets, &mut urls)
        .await
        .expect("intake");

    let stored: Vec<&str> = urls.iter().map(Url::as_str).collect();
    assert_eq!(
        stored,
        [
            "webdavs://cloud.example/share/a.bin",
            "webdav://cloud.example/share/a.bin",
            "davs://cloud.example/share/a.bin",
            "dav://cloud.example/share/a.bin",
            "https://ann:INVENTED1@files.example/a.bin",
        ]
    );
    assert!(
        database
            .list_remote_credentials()
            .await
            .expect("logins")
            .is_empty(),
        "WebDAV signs in through an authentication profile; no login is made for it"
    );
}

#[test]
fn a_declared_link_keeps_the_user_name_a_stored_login_is_found_by_and_no_password() {
    let links: Vec<DeclaredLink> = [
        "ftp://ann:INVENTED1@files.example/a.bin",
        "sftp://ann:INVENTED1@files.example/a.bin",
        "davs://ann:INVENTED1@cloud.example/a.bin",
        "s3://profile:INVENTED1@bucket/a.bin",
        "https://ann:INVENTED1@files.example/a.bin",
    ]
    .into_iter()
    .map(declared)
    .collect();
    let stored: Vec<String> = declared_addresses(&links)
        .iter()
        .map(Url::to_string)
        .collect();
    assert_eq!(
        stored,
        [
            "ftp://ann@files.example/a.bin",
            "sftp://ann@files.example/a.bin",
            "davs://cloud.example/a.bin",
            "s3://profile@bucket/a.bin",
            "https://ann:INVENTED1@files.example/a.bin",
        ]
    );
}
