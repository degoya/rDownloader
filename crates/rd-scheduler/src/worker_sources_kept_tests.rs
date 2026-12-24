//! A set of sources whose HTTP mirror broke early (RD-1650-18). With a checksum the next source
//! goes on from there; without one nothing proves that it has the same bytes, and it begins again.
//!
//! Entered behind the probe, as in `worker_sources_resume_tests.rs`.

use std::{
    io::Cursor,
    ops::ControlFlow,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use rd_core::{DownloadFile, DownloadState, Failure, RemoteTarget};
use rd_http::{AddressPolicy, RangeReader, RangeSource, RangeTransport, SourceEndpoint};
use tokio_util::sync::CancellationToken;

use super::{build_replay_client, plan_transfer, transfer};
use crate::{
    SchedulerHandle,
    pattern_server::{
        Flaws, HALF, Inside, PatternServer, SIZE, assert_intact, file_spec, half_loaded,
        package_of, until,
    },
};

const BROKE_AT: usize = 256 * 1024;
const FTP: &str = "ftp://mirror.invalid/release.bin";

/// An FTP mirror of the pattern, which notes the offsets it was asked for.
struct Mirror {
    payload: Arc<Vec<u8>>,
    offsets: Arc<Mutex<Vec<u64>>>,
}

#[async_trait::async_trait]
impl RangeSource for Mirror {
    async fn size(
        &self,
        _target: &RemoteTarget,
        _policy: Option<&AddressPolicy>,
    ) -> Result<u64, Failure> {
        Ok(self.payload.len() as u64)
    }

    async fn open_at(
        &self,
        _target: &RemoteTarget,
        offset: u64,
        _policy: Option<&AddressPolicy>,
    ) -> Result<RangeReader, Failure> {
        rd_testkit::lock(&self.offsets).push(offset);
        let rest = self.payload[usize::try_from(offset).expect("offset")..].to_vec();
        Ok(Box::new(Cursor::new(rest)))
    }
}

struct Set {
    _directory: tempfile::TempDir,
    scheduler: SchedulerHandle,
    database: rd_db::Database,
    server: PatternServer,
    file: DownloadFile,
    folder: PathBuf,
    offsets: Arc<Mutex<Vec<u64>>>,
}

impl Set {
    /// A paused download with an HTTP mirror and `second`, whose checksum is known or not.
    async fn start(second: &str, checksum: bool) -> Self {
        let directory = tempfile::tempdir().expect("temp");
        let database = rd_db::Database::open(directory.path().join("set.sqlite3"))
            .await
            .expect("database");
        // Admits nothing: the tests run the attempts themselves.
        let scheduler = crate::common::start(directory.path(), &database, 0).await;
        scheduler.storage_recovery_finished().await;
        let server = PatternServer::start().await;
        let hashes = if checksum {
            vec![sha256(&directory.path().join("payload"), &server.payload).await]
        } else {
            Vec::new()
        };
        let link = server.link("release.bin");
        let set = rd_core::SourceSet::checked(
            [
                (link.to_string(), None, None),
                (second.to_owned(), None, None),
            ],
            Some(SIZE as u64),
            &hashes,
            None,
        )
        .expect("set");
        let spec = crate::FileSpec {
            source_set: Some(Box::new(set)),
            ..file_spec("release.bin", &link)
        };
        let (files, folder) = package_of(&scheduler, directory.path(), vec![spec]).await;
        Self {
            _directory: directory,
            scheduler,
            database,
            server,
            file: files[0].clone(),
            folder,
            offsets: Arc::default(),
        }
    }

    fn ftp(&self) -> SourceEndpoint {
        let url: url::Url = FTP.parse().expect("url");
        SourceEndpoint {
            via: Some(RangeTransport {
                source: Arc::new(Mirror {
                    payload: Arc::clone(&self.server.payload),
                    offsets: Arc::clone(&self.offsets),
                }),
                target: RemoteTarget::parse(&url).expect("target"),
                policy: None,
            }),
            ..http(1, url)
        }
    }

    /// One attempt, however it ends.
    async fn attempt(&self, endpoints: Vec<SourceEndpoint>) {
        let file = crate::common::row(&self.database, self.file.id).await;
        let network = build_replay_client(&self.scheduler, &file, None, None)
            .await
            .expect("client");
        let ControlFlow::Continue(plan) =
            plan_transfer(&self.scheduler, &file, SIZE as u64, &endpoints)
                .await
                .expect("plan")
        else {
            panic!("the plan was refused");
        };
        transfer(
            &self.scheduler,
            &file,
            network,
            SIZE as u64,
            endpoints,
            plan,
            CancellationToken::new(),
        )
        .await
        .expect("transfer");
    }

    async fn completes_from(&self, endpoints: Vec<SourceEndpoint>) {
        self.attempt(endpoints).await;
        until(&self.database, self.file.id, DownloadState::Completed).await;
        assert_intact(&self.server, &self.folder.join("release.bin")).await;
    }
}

async fn sha256(path: &std::path::Path, payload: &[u8]) -> rd_core::StatedHash {
    std::fs::write(path, payload).expect("payload");
    let digest = rd_files::compute_checksum(path, rd_core::ChecksumAlgorithm::Sha256)
        .await
        .expect("digest");
    rd_core::StatedHash {
        algorithm: "sha-256".to_owned(),
        value: digest.value,
    }
}

fn http(position: u32, url: url::Url) -> SourceEndpoint {
    SourceEndpoint {
        position,
        url,
        headers: Vec::new(),
        credential_withheld: false,
        via: None,
    }
}

/// Puts half the file on record, as a connection that broke left it.
async fn half_kept(set: &Set) {
    let part = half_loaded(&set.database, &set.file, &set.folder, &set.server.payload).await;
    let transfer = set.database.load_transfer(set.file.id).await.expect("rows");
    rd_files::note_kept(&part, &transfer.chunks[0].id.to_string(), HALF)
        .await
        .expect("note");
}

#[tokio::test]
async fn an_ftp_mirror_begins_a_file_that_broke_early_again() {
    let set = Set::start(FTP, false).await;
    rd_testkit::lock(&set.server.flaws).breaks_at = Some(BROKE_AT);
    set.completes_from(vec![http(0, set.server.link("release.bin")), set.ftp()])
        .await;
    assert_eq!(*rd_testkit::lock(&set.offsets), [0]);
}

/// The first mirror has another content of the same length: only a checksum may join the two.
#[tokio::test]
async fn an_http_mirror_begins_a_file_without_a_checksum_again() {
    let second = PatternServer::start().await;
    let link = second.link("release.bin");
    let set = Set::start(link.as_str(), false).await;
    *rd_testkit::lock(&set.server.flaws) = Flaws {
        breaks_at: Some(BROKE_AT),
        inverted: true,
        ..Flaws::default()
    };
    set.completes_from(vec![http(0, set.server.link("release.bin")), http(1, link)])
        .await;
    assert_eq!(second.starts(), [0]);
}

#[tokio::test]
async fn an_http_mirror_goes_on_where_a_checksum_will_prove_the_file() {
    let second = PatternServer::start().await;
    let link = second.link("release.bin");
    let set = Set::start(link.as_str(), true).await;
    rd_testkit::lock(&set.server.flaws).breaks_at = Some(BROKE_AT);
    set.completes_from(vec![http(0, set.server.link("release.bin")), http(1, link)])
        .await;
    assert_eq!(second.starts(), [BROKE_AT as u64]);
}

/// The next attempt, with the mirror that broke waiting out its failure or asked again.
#[tokio::test]
async fn the_next_attempt_at_a_set_without_a_checksum_begins_again() {
    let set = Set::start(FTP, false).await;
    half_kept(&set).await;
    set.completes_from(vec![set.ftp()]).await;
    assert_eq!(*rd_testkit::lock(&set.offsets), [0]);

    let set = Set::start(FTP, false).await;
    half_kept(&set).await;
    set.completes_from(vec![http(0, set.server.link("release.bin"))])
        .await;
    assert_eq!(set.server.starts(), [0]);
}

#[tokio::test]
async fn the_next_attempt_at_a_set_with_a_checksum_goes_on() {
    let set = Set::start(FTP, true).await;
    half_kept(&set).await;
    set.completes_from(vec![set.ftp()]).await;
    assert_eq!(*rd_testkit::lock(&set.offsets), [HALF]);
}

/// The second HTTP mirror serves no part from inside the file.
#[tokio::test]
async fn an_http_mirror_that_refuses_the_rest_is_asked_from_the_start() {
    let second = PatternServer::start().await;
    *rd_testkit::lock(&second.flaws) = Flaws {
        inside: Inside::TheWholeFile,
        ..Flaws::default()
    };
    let link = second.link("release.bin");
    let set = Set::start(link.as_str(), true).await;
    rd_testkit::lock(&set.server.flaws).breaks_at = Some(BROKE_AT);
    set.completes_from(vec![http(0, set.server.link("release.bin")), http(1, link)])
        .await;
    assert_eq!(second.starts(), [0, 0]);
}

/// Two contents were joined and the checksum says so. The attempt fails, and the next one does
/// not go on from the same bytes.
#[tokio::test]
async fn a_checksum_that_fails_after_a_continuation_gives_the_bytes_up() {
    let second = PatternServer::start().await;
    let link = second.link("release.bin");
    let set = Set::start(link.as_str(), true).await;
    *rd_testkit::lock(&set.server.flaws) = Flaws {
        breaks_at: Some(BROKE_AT),
        inverted: true,
        ..Flaws::default()
    };
    set.attempt(vec![
        http(0, set.server.link("release.bin")),
        http(1, link.clone()),
    ])
    .await;
    let failed = crate::common::row(&set.database, set.file.id).await;
    assert_eq!(failed.state, DownloadState::Failed);
    let code = failed.last_error.and_then(|failure| failure.code);
    assert_eq!(code.as_deref(), Some(crate::finish::CHECKSUM_MISMATCH_CODE));
    assert_eq!(failed.committed_bytes.get(), 0);
    let part = set
        .folder
        .join(".rdownloader")
        .join(format!("{}.part", set.file.id));
    assert!(!part.exists() && !rd_files::kept_notes(&part)[0].exists());

    set.scheduler.resume(set.file.id).await.expect("retry");
    // What a worker does ahead of the probe, behind which the next attempt begins.
    set.database
        .transition_download(set.file.id, DownloadState::Resolving)
        .await
        .expect("resolving");
    set.completes_from(vec![http(1, link)]).await;
    assert_eq!(second.starts(), [BROKE_AT as u64, 0]);
}

/// The same check after an ordinary download: what is on the disk is left as it is.
#[tokio::test]
async fn a_checksum_that_fails_without_a_continuation_leaves_the_file() {
    let set = Set::start(FTP, true).await;
    rd_testkit::lock(&set.server.flaws).inverted = true;
    set.attempt(vec![http(0, set.server.link("release.bin"))])
        .await;
    let failed = crate::common::row(&set.database, set.file.id).await;
    assert_eq!(failed.state, DownloadState::Failed);
    assert_eq!(failed.committed_bytes.get(), SIZE as u64);
}
