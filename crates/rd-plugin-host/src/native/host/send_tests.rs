//! Which request the host takes for an account's sign-in (RD-1730-01), against the bundled
//! provider rows.

use std::sync::Arc;

use rd_db::NewAccount;
use rd_http::{ClientPool, NetworkDefaults};
use rd_plugin_api::{ClientIdentity, HostHttpRequest, HostRequestValue, RequestAuthority};
use tokio::sync::RwLock;

use super::NativeHost;
use crate::native::sessions::{SessionUse, with_session_use};

const RAPIDGATOR: &str = "019d0000-0000-7000-8000-000000000003";

fn request(value: &str) -> HostHttpRequest {
    HostHttpRequest {
        method: "GET".to_owned(),
        url: "https://rapidgator.net/api/v2/user/login"
            .parse()
            .expect("url"),
        query: vec![HostRequestValue {
            name: "value".to_owned(),
            value_template: value.to_owned(),
        }],
        headers: Vec::new(),
        body: Vec::new(),
        granted_secret: None,
        authority: RequestAuthority::Provider,
        write_methods: false,
    }
}

#[tokio::test]
async fn only_the_providers_own_plugin_shares_and_only_the_request_with_the_secret() {
    crate::native::register_bundled_providers_for_tests();
    let dir = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(dir.path().join("db.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(dir.path().join("secrets"))
        .await
        .expect("secret store");
    let host = NativeHost::new(
        database,
        ClientPool::default(),
        secrets,
        Arc::new(RwLock::new(NetworkDefaults::default())),
        None,
    );
    let mut accounts = Vec::new();
    for provider in ["rapidgator", "ddownload"] {
        let account = host
            .database
            .create_account(NewAccount {
                provider: provider.to_owned(),
                label: provider.to_owned(),
                username: Some("somebody".to_owned()),
                credential_mode: None,
                secret_ref: None,
                cookie_ref: None,
                proxy_profile_id: None,
                enabled: true,
            })
            .await
            .expect("account");
        accounts.push(ClientIdentity {
            account_id: Some(account.id),
            proxy_profile_id: None,
            tls_revision: 0,
        });
    }
    let place = async |plugin: Option<&str>, identity: &ClientIdentity, value: &str| {
        let call = plugin.map(|id| SessionUse::new(id.to_owned(), "1.0.0".to_owned(), false));
        with_session_use(call, host.kept_sign_in(identity, &request(value)))
            .await
            .expect("read")
            .map(|(_, _, token_at)| token_at)
    };
    let secret = "{{secret:rapidgator_password}}";
    let account = &accounts[0];
    assert_eq!(
        place(Some(RAPIDGATOR), account, secret).await.as_deref(),
        Some("response.token")
    );
    assert_eq!(place(Some(RAPIDGATOR), account, "a-token").await, None);
    assert_eq!(place(Some("another-plugin"), account, secret).await, None);
    assert_eq!(place(None, account, secret).await, None);
    // A provider that names no place signs in as before.
    let other = "{{secret:ddownload_password}}";
    assert_eq!(place(Some(RAPIDGATOR), &accounts[1], other).await, None);
}
