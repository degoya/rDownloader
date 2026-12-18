//! RD-1540-05: the name a runner reports for a finished file is stored as one plain path
//! component. The torrent runner reported the metadata's name unchecked, and `../x` or `/abs/x`
//! made a file outside the package folder the row's payload.

use std::{path::Path, sync::Arc, time::Duration};

use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState};
use tokio_util::sync::CancellationToken;

use crate::{
    ExternalRunner, FileSpec, PackageSpec, RunLimits, RunOutcome, SchedulerConfig, SchedulerHandle,
};

/// Finishes every file at once under the name its source's path names, as a torrent runner
/// reports the torrent's name.
struct NamedAfterSource;

#[async_trait::async_trait]
impl ExternalRunner for NamedAfterSource {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Ftp
    }

    fn slot_capacity(&self) -> usize {
        4
    }

    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability::default()
    }

    async fn run(
        &self,
        file: &DownloadFile,
        _package: &DownloadPackage,
        _cancellation: CancellationToken,
        _limits: RunLimits,
    ) -> anyhow::Result<RunOutcome> {
        let reported = file
            .source
            .query_pairs()
            .find(|(key, _)| key == "name")
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default();
        Ok(RunOutcome::Completed {
            final_name: reported,
        })
    }
}

async fn scheduler(directory: &Path) -> (SchedulerHandle, rd_db::Database) {
    let database = rd_db::Database::open(directory.join("names.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let scheduler = SchedulerHandle::start(
        database.clone(),
        SchedulerConfig::for_directory(directory.join("downloads")),
        secrets,
        None,
        vec![Arc::new(NamedAfterSource)],
    )
    .await
    .expect("scheduler");
    (scheduler, database)
}

fn file_reporting(index: usize, name: &str) -> FileSpec {
    let mut source: url::Url = format!("ftp://host.example/release-{index}.bin")
        .parse()
        .expect("url");
    source.query_pairs_mut().append_pair("name", name);
    FileSpec {
        source,
        file_name: format!("release-{index}.bin"),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::default(),
        kind: DownloadKind::Ftp,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        skipped: false,
        enrichment: Vec::new(),
        secret_fragment: None,
        source_set: None,
    }
}

async fn completed(database: &rd_db::Database, file: &DownloadFile) -> DownloadFile {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let current = database
            .get_download(file.id)
            .await
            .expect("read")
            .expect("the row");
        if current.state == DownloadState::Completed {
            return current;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the row never completed; it is {:?} with {:?}",
            current.state,
            current.last_error
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_reported_name_that_leaves_the_folder_is_stored_as_one_plain_name() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let reported = ["../x", "/abs/x", "../../.bashrc", "Release"];
    let (_, files) = scheduler
        .enqueue_package(
            PackageSpec {
                name: "release".to_owned(),
                destination: directory.path().join("storage"),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                password: None,
                start_paused: false,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            reported
                .iter()
                .enumerate()
                .map(|(index, name)| file_reporting(index, name))
                .collect(),
        )
        .await
        .expect("enqueue");

    for (file, reported) in files.iter().zip(reported) {
        let stored = completed(&database, file).await.file_name;
        let mut parts = Path::new(&stored).components();
        assert!(
            matches!(
                (parts.next(), parts.next()),
                (Some(std::path::Component::Normal(_)), None)
            ),
            "{reported:?} was stored as {stored:?}"
        );
        if reported == "Release" {
            assert_eq!(stored, "Release", "a plain name is kept as it is");
        } else {
            assert_ne!(stored, reported);
        }
    }
}
