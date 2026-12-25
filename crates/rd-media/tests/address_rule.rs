//! RD-1670-01 — what yt-dlp opens itself is held to the link's address rule, in the probe as in
//! the download: a page that leads into the own network ends under the reason a refused link has,
//! and any other page works as without a rule.

#![cfg(unix)]

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use rd_core::{
    AuthProfileSelection, DownloadFile, DownloadKind, DownloadPackage, DownloadState,
    MediaSettings, PackageId,
};
use rd_db::{Database, NewDownload, NewPackage};
use rd_media::{MediaProbe as _, MediaRunner, YtDlpProbe};
use rd_scheduler::{ExternalRunner, RunOutcome, ToolNetworkSource};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// Pages of a literal public address: nothing here asks a resolver.
const LEADS_INSIDE: &str = "https://93.184.216.34/inside";
const HARMLESS: &str = "https://93.184.216.34/watch";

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
            file_name: "clip.mp4".to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            initial_state: DownloadState::Queued,
            kind: DownloadKind::Media,
            media: Some(selection(source)),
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

fn selection(page: &str) -> rd_core::MediaSelection {
    serde_json::from_value(serde_json::json!({
        "page_url": page,
        "variant_id": "best",
        "format": "bv*+ba/b",
        "ext": "mp4",
        "kind": "video",
    }))
    .expect("selection")
}

/// The shared fixture; the page that leads inside asks for this machine first, through the
/// proxy it was given, and fails as yt-dlp does.
fn settings(directory: &Path) -> Arc<RwLock<MediaSettings>> {
    let fixture = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("tests/fixtures/fake-yt-dlp.sh");
    let tool = executable(
        &directory.join("yt-dlp"),
        &format!(
            "#!/bin/sh\n\
             page=$(cat)\n\
             case \"$page $*\" in *http*) printf '%s\\n' \"$*\" >> '{log}' ;; esac\n\
             case \"$page $*\" in */inside*)\n\
               curl -s -o /dev/null -w '%{{http_code}}\\n' http://127.0.0.1:9/ >> '{log}'\n\
               echo 'ERROR: unable to download webpage: HTTP Error 403' >&2\n\
               exit 1 ;;\n\
             esac\n\
             printf '%s\\n' \"$page\" | '{fixture}' \"$@\"\n",
            log = directory.join("log").display(),
            fixture = fixture.display(),
        ),
    );
    Arc::new(RwLock::new(MediaSettings {
        media_ytdlp_executable: Some(tool.to_string_lossy().into_owned()),
        media_ffmpeg_executable: Some(fixture.to_string_lossy().into_owned()),
        ..MediaSettings::default()
    }))
}

async fn database(directory: &Path) -> Database {
    Database::open(directory.join("rule.sqlite"))
        .await
        .expect("database")
}

fn log(directory: &Path) -> String {
    let said = std::fs::read_to_string(directory.join("log")).expect("log");
    // The gateway's address holds a password, so it is in no argument list.
    assert!(!said.contains("127.0.0.1"), "{said}");
    said
}

#[tokio::test]
async fn the_probe_keeps_the_rule_of_a_proposed_link() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database(temp.path()).await;
    let probe = YtDlpProbe::new(settings(temp.path()))
        .with_tool_network(network(temp.path(), &database).await);
    let rule = rd_http::AddressPolicy::new(false);
    let failure = probe
        .probe(
            &LEADS_INSIDE.parse().expect("url"),
            AuthProfileSelection::Auto,
            Some(&rule),
        )
        .await
        .expect_err("refused");
    assert_eq!(
        failure.code.as_deref(),
        Some(rd_core::CODE_INTERNAL_ADDRESS)
    );
    assert!(log(temp.path()).contains("\n403\n"));

    let found = probe
        .probe(
            &HARMLESS.parse().expect("url"),
            AuthProfileSelection::Auto,
            Some(&rule),
        )
        .await
        .expect("probe");
    assert_eq!(found.len(), 1);
}

#[tokio::test]
async fn the_download_keeps_the_rule_of_a_proposed_link() {
    let temp = tempfile::tempdir().expect("tempdir");
    let directory = temp.path();
    let database = database(directory).await;
    let secrets = rd_secrets::SecretStore::open(directory.join("vault"))
        .await
        .expect("secrets");
    let runner = MediaRunner::new(database.clone(), secrets, settings(directory))
        .with_tool_network(network(directory, &database).await);

    let (file, package) = queued(directory, &database, LEADS_INSIDE).await;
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

    let (file, package) = queued(directory, &database, HARMLESS).await;
    let outcome = runner
        .run(&file, &package, CancellationToken::new(), limits())
        .await
        .expect("run");
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "unexpected outcome {outcome:?}"
    );
    // What yt-dlp would fetch past an HTTP proxy is left out.
    assert!(
        log(directory).contains("[protocol!^=rtmp][protocol!^=rtsp][protocol!^=mms]"),
        "the formats were not filtered"
    );
}
