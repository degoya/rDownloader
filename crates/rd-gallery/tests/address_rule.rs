//! RD-1670-01 — what gallery-dl opens itself is held to the link's address rule: a run whose page
//! leads into the own network ends under the reason a refused link has.

#![cfg(unix)]

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState, PackageId};
use rd_db::{Database, NewDownload, NewPackage};
use rd_scheduler::{ExternalRunner, RunOutcome, ToolNetworkSource};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

async fn network(directory: &Path, database: &Database) -> ToolNetworkSource {
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    ToolNetworkSource::new(
        database.clone(),
        secrets,
        Arc::new(RwLock::new(rd_http::NetworkDefaults::default())),
    )
}

/// A run under the rule of a link that a document or a page proposed.
fn limits() -> rd_scheduler::RunLimits {
    rd_scheduler::RunLimits {
        max_parallel_requests: 1,
        bandwidth: rd_limits::ScopedLimiter::unlimited(),
        address_policy: Some(rd_http::AddressPolicy::new(false)),
    }
}

async fn queued(
    directory: &Path,
    database: &Database,
    source: &str,
) -> (DownloadFile, DownloadPackage) {
    let package = database
        .create_package(NewPackage {
            id: PackageId::new(),
            name: "set".to_owned(),
            destination: directory.join("pkg").to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let file = database
        .create_download(NewDownload {
            id: rd_core::DownloadId::new(),
            package_id: package.id,
            source: source.parse().expect("url"),
            file_name: "set".to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            initial_state: DownloadState::Queued,
            kind: DownloadKind::Gallery,
            media: None,
            replay: None,
            remote_credential_id: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("download");
    (file, package)
}

fn executable(path: &Path, text: &str) -> PathBuf {
    std::fs::write(path, text).expect("script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path.to_owned()
}

#[tokio::test]
async fn an_address_the_rule_refuses_ends_the_run() {
    let temp = tempfile::tempdir().expect("tempdir");
    let directory = temp.path();
    let log = directory.join("log");
    // A page that redirects to this machine; curl reads the proxy as gallery-dl does.
    let tool = executable(
        &directory.join("gallery-dl"),
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = '--version' ]; then echo 'gallery-dl 1.30.0'; exit 0; fi\n\
             printf '%s\\n' \"$*\" > '{log}'\n\
             curl -s -o /dev/null -w '%{{http_code}}' http://127.0.0.1:9/ >> '{log}'\n\
             echo 'error: 403 Client Error' >&2\n\
             exit 1\n",
            log = log.display(),
        ),
    );
    let database = Database::open(directory.join("rule.sqlite"))
        .await
        .expect("database");
    let runner = rd_gallery::GalleryRunner::new(
        database.clone(),
        Arc::new(RwLock::new(rd_core::GallerySettings {
            gallery_executable: Some(tool.to_string_lossy().into_owned()),
            ..rd_core::GallerySettings::default()
        })),
    )
    .with_tool_network(network(directory, &database).await);
    // A literal public address: nothing here asks a resolver.
    let (file, package) = queued(directory, &database, "https://93.184.216.34/page").await;
    let outcome = runner
        .run(&file, &package, CancellationToken::new(), limits())
        .await
        .expect("run");
    let RunOutcome::Failed(failure) = outcome else {
        panic!("unexpected outcome {outcome:?}");
    };
    assert_eq!(
        failure.code.as_deref(),
        Some(rd_core::CODE_INTERNAL_ADDRESS)
    );
    let said = std::fs::read_to_string(&log).expect("log");
    assert!(said.ends_with("403"), "{said}");
    // gallery-dl reads the environment's proxy only when told to.
    assert!(said.contains("proxy-env=true"), "{said}");
    // The gateway's address holds a password, so it is in no argument list.
    assert!(!said.contains("127.0.0.1"), "{said}");
}
