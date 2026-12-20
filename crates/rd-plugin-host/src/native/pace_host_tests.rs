//! The spacing of one key's requests through the host's own path and the bundled DDownload
//! row, which declares three a second (RD-1591-03).

use std::sync::Arc;
use std::time::{Duration, Instant};

use rd_db::NewAccount;
use rd_http::{ClientPool, NetworkDefaults};
use rd_plugin_api::{ClientIdentity, HostHttpRequest, HostRequestValue};
use tokio::sync::RwLock;

use super::NativeHost;

async fn ddownload_account(dir: &std::path::Path) -> (NativeHost, ClientIdentity) {
    crate::native::register_bundled_providers_for_tests();
    let database = rd_db::Database::open(dir.join("db.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(dir.join("secrets"))
        .await
        .expect("secret store");
    let host = NativeHost::new(
        database,
        ClientPool::default(),
        secrets,
        Arc::new(RwLock::new(NetworkDefaults::default())),
        None,
    );
    let secret_ref = host
        .secrets
        .put_string("0123456789abcdef".to_owned())
        .await
        .expect("put secret");
    let id = host
        .database
        .create_account(NewAccount {
            provider: "ddownload".to_owned(),
            label: "Test".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: Some(secret_ref),
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("create account")
        .id;
    let identity = ClientIdentity {
        account_id: Some(id),
        proxy_profile_id: None,
        tls_revision: 0,
    };
    (host, identity)
}

fn request(url: &str, key: bool) -> HostHttpRequest {
    HostHttpRequest {
        method: "GET".to_owned(),
        url: url.parse().expect("url"),
        query: if key {
            vec![HostRequestValue {
                name: "key".to_owned(),
                value_template: "{{secret:ddownload_api_key}}".to_owned(),
            }]
        } else {
            Vec::new()
        },
        headers: Vec::new(),
        body: Vec::new(),
        granted_secret: None,
        authority: rd_plugin_api::RequestAuthority::Provider,
        write_methods: false,
    }
}

#[tokio::test]
async fn four_keyed_requests_take_a_second_and_pages_without_the_key_do_not_wait() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (host, identity) = ddownload_account(dir.path()).await;
    let api = request("https://api-v2.ddownload.com/api/file/info", true);

    let start = Instant::now();
    for _ in 0..4 {
        host.pace_keyed_request(&identity, &api)
            .await
            .expect("paced");
    }
    let keyed = start.elapsed();
    assert!(keyed >= Duration::from_millis(990), "{keyed:?}");
    assert!(keyed < Duration::from_millis(1600), "{keyed:?}");

    let page = request("https://ddownload.com/abc123xyz", false);
    let start = Instant::now();
    for _ in 0..10 {
        host.pace_keyed_request(&identity, &page)
            .await
            .expect("not paced");
    }
    assert!(start.elapsed() < Duration::from_millis(200));
}
