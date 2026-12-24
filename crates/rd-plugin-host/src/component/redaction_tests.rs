//! PL-02: a credential the host expanded into a plugin's request is masked in that plugin's
//! log, like a cookie the plugin read. A provider that echoes it in its answer hands it to the
//! plugin, and from there `host::log` wrote it out as it was.

use std::sync::Arc;

use rd_http::{ClientPool, NetworkDefaults};
use rd_plugin_api::ClientIdentity;
use tokio::sync::RwLock;

use super::wit_http;
use crate::{OwnEndpoints, PluginLimits, ResolverService, SandboxEngine};

pub(super) const TOKEN: &str = "webhook-token-4711";

/// The application's host over an empty database, and the vault reference of [`TOKEN`].
pub(super) async fn host_with_token(
    directory: &std::path::Path,
) -> (Arc<dyn rd_plugin_api::ResolverHost>, String) {
    let database = rd_db::Database::open(directory.join("db.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secret store");
    let reference = secrets
        .put_string(TOKEN.to_owned())
        .await
        .expect("put secret");
    let service = ResolverService::new(
        database,
        ClientPool::default(),
        secrets,
        Arc::new(RwLock::new(NetworkDefaults::default())),
        None,
        OwnEndpoints::default(),
    );
    (service.host(), reference)
}

#[tokio::test]
async fn a_secret_expanded_into_a_request_is_masked_in_the_plugins_log() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (host, reference) = host_with_token(directory.path()).await;
    let sandbox = SandboxEngine::new(PluginLimits::default()).expect("sandbox");
    let mut store = sandbox
        .create_extension_store(
            vec!["127.0.0.1".to_owned()],
            Some(host),
            ClientIdentity {
                account_id: None,
                proxy_profile_id: None,
                tls_revision: 0,
            },
            Some(reference),
            false,
        )
        .expect("store");
    assert_eq!(store.data().redact_log(TOKEN), TOKEN, "nothing known yet");

    // This machine is refused only after the request was built, so the secret was expanded
    // and nothing was sent.
    let refused = wit_http::Host::http_request(
        store.data_mut(),
        "GET".to_owned(),
        "http://127.0.0.1:9/hook".to_owned(),
        Vec::new(),
        vec![wit_http::RequestHeader {
            name: "Authorization".to_owned(),
            value_template: "Bearer {{secret}}".to_owned(),
        }],
        Vec::new(),
    )
    .await;

    assert!(refused.is_err(), "a request to this machine is refused");
    assert_eq!(
        store.data().redact_log(&format!("echo: {TOKEN}")),
        "echo: [REDACTED]"
    );
}

/// The same for the pair `{{basic}}` stands for (RD-1650-10), encoded as it is on the wire, and
/// only the invocation's own host is asked at all.
#[tokio::test]
async fn the_granted_login_is_masked_and_refused_for_another_host() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (host, reference) = host_with_token(directory.path()).await;
    let sandbox = SandboxEngine::new(PluginLimits::default()).expect("sandbox");
    let mut store = sandbox
        .create_extension_store(
            vec!["127.0.0.1".to_owned()],
            Some(host),
            ClientIdentity {
                account_id: None,
                proxy_profile_id: None,
                tls_revision: 0,
            },
            Some(reference),
            true,
        )
        .expect("store");
    store.data_mut().granted_username = Some("dav".to_owned());
    // base64 of `dav:webhook-token-4711`.
    let pair = "ZGF2OndlYmhvb2stdG9rZW4tNDcxMQ==";

    for (target, own_host) in [
        ("http://cloud.example/dav", false),
        // Refused only after the request was built, so the pair was made and nothing sent.
        ("http://127.0.0.1:9/dav", true),
    ] {
        assert_eq!(store.data().redact_log(pair), pair, "nothing known yet");
        let failure = wit_http::Host::http_request(
            store.data_mut(),
            "PUT".to_owned(),
            target.to_owned(),
            Vec::new(),
            vec![wit_http::RequestHeader {
                name: "Authorization".to_owned(),
                value_template: "Basic {{basic}}".to_owned(),
            }],
            Vec::new(),
        )
        .await
        .expect_err("refused");
        assert_eq!(
            failure.code.as_deref() != Some("plugin.http_target_not_allowed"),
            own_host,
            "{failure:?}"
        );
        let told = format!("{failure:?}");
        assert!(!told.contains(pair) && !told.contains(TOKEN), "{told}");
    }
    assert_eq!(
        store.data().redact_log(&format!("echo: {pair} {TOKEN}")),
        "echo: [REDACTED] [REDACTED]"
    );
}
