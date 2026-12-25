//! RD-1680-06 — yt-dlp reads the page's address from its standard input, for the check as for the
//! download.

#![cfg(unix)]

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use rd_core::{
    AuthProfileSelection, DownloadKind, DownloadState, MediaKind, MediaSettings, PackageId,
};
use rd_db::{Database, NewDownload, NewPackage};
use rd_media::{MediaProbe as _, MediaRunner, YtDlpProbe};
use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

const PAGE: &str = "https://alice:invented@video.example/watch?key=a%23b#chapter-2";

/// The shared fixture behind a script that writes each run's arguments to `args` and what it was
/// given on its standard input to `input`.
fn settings(directory: &Path) -> Arc<RwLock<MediaSettings>> {
    let fixture = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("tests/fixtures/fake-yt-dlp.sh");
    let tool = directory.join("yt-dlp");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = '--version' ]; then exec '{fixture}' --version; fi\n\
             printf '%s\\n' \"$*\" > '{args}'\n\
             cat > '{input}'\n\
             exec '{fixture}' \"$@\" < '{input}'\n",
            fixture = fixture.display(),
            args = directory.join("args").display(),
            input = directory.join("input").display(),
        ),
    )
    .expect("script");
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    Arc::new(RwLock::new(MediaSettings {
        media_ytdlp_executable: Some(tool.to_string_lossy().into_owned()),
        media_ffmpeg_executable: Some(fixture.to_string_lossy().into_owned()),
        ..MediaSettings::default()
    }))
}

/// The last run read the address, whole and alone, from its standard input.
fn assert_read_from_input(directory: &Path) {
    let args = std::fs::read_to_string(directory.join("args")).expect("args");
    assert!(!args.contains("video.example"), "{args}");
    assert!(args.contains("--batch-file -"), "{args}");
    assert_eq!(
        std::fs::read_to_string(directory.join("input")).expect("input"),
        format!("{PAGE}\n")
    );
}

#[tokio::test]
async fn the_check_reads_the_address_from_its_input() {
    let temp = tempfile::tempdir().expect("tempdir");
    let found = YtDlpProbe::new(settings(temp.path()))
        .probe(
            &PAGE.parse().expect("url"),
            AuthProfileSelection::None,
            None,
        )
        .await
        .expect("probe");
    assert_eq!(found.len(), 1);
    assert_read_from_input(temp.path());
}

#[tokio::test]
async fn the_download_reads_the_address_from_its_input() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = Database::open(temp.path().join("media.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(temp.path().join("secrets"))
        .await
        .expect("secret store");
    let package = database
        .create_package(NewPackage {
            id: PackageId::new(),
            name: "clip".to_owned(),
            destination: temp.path().join("pkg").to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let selection = rd_core::MediaSelection {
        page_url: PAGE.parse().expect("url"),
        variant_id: "best".to_owned(),
        format: "b".to_owned(),
        kind: MediaKind::Video,
        ext: "mp4".to_owned(),
        title: "clip".to_owned(),
        contract_version: rd_core::MEDIA_CONTRACT_VERSION,
        criteria: None,
        resolved: None,
    };
    let file = database
        .create_download(NewDownload {
            id: rd_core::DownloadId::new(),
            package_id: package.id,
            source: selection.page_url.clone(),
            file_name: "clip.mp4".to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: AuthProfileSelection::None,
            initial_state: DownloadState::Queued,
            kind: DownloadKind::Media,
            media: Some(selection),
            replay: None,
            remote_credential_id: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("download");
    let outcome = MediaRunner::new(database.clone(), secrets, settings(temp.path()))
        .run(
            &file,
            &package,
            CancellationToken::new(),
            rd_scheduler::RunLimits {
                max_parallel_requests: 1,
                bandwidth: rd_limits::ScopedLimiter::unlimited(),
                address_policy: None,
            },
        )
        .await
        .expect("run");
    let RunOutcome::Completed { final_name } = outcome else {
        panic!("unexpected outcome {outcome:?}");
    };
    assert_eq!(final_name, "clip.mp4");
    assert_read_from_input(temp.path());
}
