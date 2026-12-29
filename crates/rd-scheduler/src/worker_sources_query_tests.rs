//! RD-1640-05 for a download with several sources: a document named them and no plugin
//! resolved one, so the account's credential goes to none of them, not to a mirror on its
//! provider's own host either, in the probe and in the transfer.
//!
//! Entered behind the address rule, which isolates every source on this machine; the probe, the
//! plan and the transfer are the ones an attempt runs. `127.0.0.1` is the provider, `localhost`
//! the other mirror.

use rd_core::{DownloadFile, DownloadState, SourceSet};
use rd_http::{
    SourceEndpoint,
    test_support::{Reply, TestCa, entries, tls_service},
};
use rd_provider_registry::{
    CredentialKind, DynamicProvider, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth,
};
use tokio_util::sync::CancellationToken;

use super::{NetworkClient, build_replay_client, plan_transfer, probe::http_endpoint, transfer};
use crate::{
    SchedulerHandle,
    pattern_server::{SIZE, file_spec, package_of, scheduler, until},
};

const USER: &str = "canary.person@x41.test";
const KEY: &str = "canary/key+7d2e";

/// The three ways a provider's row puts the credential on a transfer.
fn ways() -> [(&'static str, CredentialKind, TransferAuth); 3] {
    [
        (
            "query",
            CredentialKind::UsernamePassword,
            TransferAuth::Query {
                username: "userid".to_owned(),
                secret: "apikey".to_owned(),
            },
        ),
        (
            "basic",
            CredentialKind::UsernamePassword,
            TransferAuth::Basic,
        ),
        ("bearer", CredentialKind::OAuth, TransferAuth::None),
    ]
}

fn register(credentials: CredentialKind, transfer_auth: TransferAuth) {
    let rejected = rd_provider_registry::replace_dynamic(vec![DynamicProvider {
        plugin_id: "plugin-query-mirror".to_owned(),
        spec: ProviderSpec {
            slug: "query_mirror".to_owned(),
            display_name: "Query mirror".to_owned(),
            kind: ProviderKind::Hoster,
            credentials,
            username_required: true,
            transfer_auth,
            secrets: vec![SecretSlot {
                reference: "query_mirror_secret".to_owned(),
                domains: vec!["127.0.0.1".to_owned()],
                mode: None,
                filled_by: SecretFilledBy::Person,
                requests_per_second: None,
            }],
            request_domains: vec!["127.0.0.1".to_owned()],
            session_token: None,
            cookie_scope: None,
            match_hosts: Vec::new(),
            host_aliases: Vec::new(),
            source: ProviderSource::Plugin,
            plugin_id: Some("plugin-query-mirror".to_owned()),
            plugin_version: Some("1.0.0".to_owned()),
        },
    }]);
    assert!(rejected.is_empty(), "{rejected:?}");
}

/// One paused download `name` of `link`, with `mirror` as its source, through an account of the
/// provider above.
async fn download(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    directory: &std::path::Path,
    link: &url::Url,
    mirror: &url::Url,
    name: &str,
) -> DownloadFile {
    let secret = scheduler
        .secrets
        .put_string(KEY.to_owned())
        .await
        .expect("vault");
    let account = database
        .create_account(rd_db::NewAccount {
            provider: "query_mirror".to_owned(),
            label: name.to_owned(),
            username: Some(USER.to_owned()),
            credential_mode: None,
            secret_ref: Some(secret),
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    let set = SourceSet::checked(
        [(mirror.to_string(), None, None)],
        Some(SIZE as u64),
        &[],
        None,
    )
    .expect("set");
    let spec = crate::FileSpec {
        account_id: Some(account.id),
        source_set: Some(Box::new(set)),
        ..file_spec(name, link)
    };
    let (files, _) = package_of(scheduler, directory, vec![spec]).await;
    crate::common::row(database, files[0].id).await
}

#[tokio::test]
async fn no_mirror_gets_the_accounts_credential() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let ca = TestCa::new();
    let payload = vec![7_u8; SIZE];
    let (port, seen) = tls_service(ca.server(&["127.0.0.1", "localhost"]), move |head| {
        // The other mirror sends this one back to an address of the provider's.
        if head.contains(" /away ") {
            let port = head
                .lines()
                .find_map(|line| line.strip_prefix("host: localhost:"))
                .unwrap_or("0");
            let target = format!("https://127.0.0.1:{port}/chosen");
            return Reply::http("302 Found", &[("location", &target)], b"");
        }
        Reply::file(head, &payload)
    })
    .await;
    scheduler
        .update_runtime_settings(crate::RuntimeSettings {
            custom_ca_pem: Some(ca.pem.clone()),
            max_retries: 0,
            ..crate::RuntimeSettings::default()
        })
        .await
        .expect("trust the fixture CA");
    let at = |host: &str, path: &str| -> url::Url {
        format!("https://{host}:{port}/{path}")
            .parse()
            .expect("url")
    };
    let link = |host: &str| at(host, "getfile.php?link=x");

    // Each mirror alone, so the transfer reaches both hosts whichever the engine prefers. The
    // download's own address is the provider's every time, and so is its account.
    for (way, credentials, transfer_auth) in ways() {
        register(credentials, transfer_auth);
        for (mirrored, kept, name) in [
            (link("localhost"), link("localhost"), "foreign"),
            (link("127.0.0.1"), link("127.0.0.1"), "own"),
            (at("localhost", "away"), at("127.0.0.1", "chosen"), "chosen"),
        ] {
            let name = format!("{way}-{name}.bin");
            let own = link("127.0.0.1");
            let file = download(
                &scheduler,
                &database,
                directory.path(),
                &own,
                &mirrored,
                &name,
            )
            .await;
            let network = build_replay_client(&scheduler, &file, None, None)
                .await
                .expect("client");
            let sources = database.download_sources(file.id).await.expect("sources");
            let [source] = sources.as_slice() else {
                panic!("one source: {sources:?}");
            };
            let (endpoint, size) = http_endpoint(&scheduler, &file, &network, source)
                .await
                .expect("probe")
                .expect("a source")
                .expect("an endpoint");
            assert_eq!(endpoint.url, kept, "the kept address");
            assert_eq!(size, Some(SIZE as u64));
            let asked = entries(&seen).len();
            fetch(&scheduler, &file, network, endpoint).await;
            assert!(entries(&seen).len() > asked, "{kept} was not fetched from");
            until(&database, file.id, DownloadState::Completed).await;
        }
        for head in entries(&seen) {
            for sent in ["authorization:", "userid", "apikey", "canary"] {
                assert!(!head.contains(sent), "{way}: {sent} went along: {head}");
            }
        }
    }
}

async fn fetch(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    network: NetworkClient,
    endpoint: SourceEndpoint,
) {
    let endpoints = vec![endpoint];
    let std::ops::ControlFlow::Continue(plan) =
        plan_transfer(scheduler, file, SIZE as u64, &endpoints)
            .await
            .expect("plan")
    else {
        panic!("the plan was refused");
    };
    transfer(
        scheduler,
        file,
        network,
        SIZE as u64,
        endpoints,
        plan,
        CancellationToken::new(),
    )
    .await
    .expect("transfer");
}
