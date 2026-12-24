//! What a connection that broke early left is continued where that works, and never costs the
//! download more than starting over did (RD-1650-18). It is continued only where the server
//! confirms the file, or a checksum will.

use rd_core::{ChunkId, DownloadFile, DownloadState};

use crate::{
    SchedulerHandle,
    common::row,
    part_progress::continuation_proven,
    pattern_server::{
        Flaws, HALF, Inside, PatternServer, SIZE, assert_intact, half_loaded, package, scheduler,
        until,
    },
};

/// Where the first connection breaks: far below a checkpoint's worth.
const BROKE_AT: usize = 256 * 1024;

/// A download whose first attempt broke at [`BROKE_AT`] and failed.
struct Broken {
    _directory: tempfile::TempDir,
    scheduler: SchedulerHandle,
    database: rd_db::Database,
    server: PatternServer,
    file: DownloadFile,
    folder: std::path::PathBuf,
}

async fn broken() -> Broken {
    broken_with(
        "release.bin",
        Flaws {
            etag: Some("first"),
            ..Flaws::default()
        },
    )
    .await
}

/// The same behind `link`, on a server that is as `flaws` say.
async fn broken_with(link: &str, flaws: Flaws) -> Broken {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    *rd_testkit::lock(&server.flaws) = Flaws {
        breaks_at: Some(BROKE_AT),
        ..flaws
    };
    let (files, folder) = package(&scheduler, directory.path(), &[server.link(link)]).await;
    let file = files[0].clone();
    scheduler.resume(file.id).await.expect("start");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while row(&database, file.id).await.state != DownloadState::Failed {
        assert!(tokio::time::Instant::now() < deadline, "it never broke");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    Broken {
        _directory: directory,
        scheduler,
        database,
        server,
        file,
        folder,
    }
}

impl Broken {
    /// The next attempt, at a server that is now as `flaws` say, brings the whole file.
    async fn completes_with(&self, flaws: Flaws) {
        *rd_testkit::lock(&self.server.flaws) = flaws;
        self.scheduler.resume(self.file.id).await.expect("retry");
        until(&self.database, self.file.id, DownloadState::Completed).await;
        assert_intact(&self.server, &self.folder.join("release.bin")).await;
        // The folder is cleared before the row is finished; what still stands there stays.
        if let Ok(left) = std::fs::read_dir(self.folder.join(".rdownloader")) {
            let left: Vec<_> = left.flatten().map(|entry| entry.file_name()).collect();
            panic!("the staging folder was left, with {left:?} in it");
        }
    }
}

#[tokio::test]
async fn an_unchanged_file_goes_on_where_it_broke() {
    let broken = broken().await;
    broken
        .completes_with(Flaws {
            etag: Some("first"),
            ..Flaws::default()
        })
        .await;
    assert_eq!(broken.server.starts().last(), Some(&(BROKE_AT as u64)));
}

/// `Last-Modified` alone confirms the file as well.
#[tokio::test]
async fn a_file_with_the_same_date_goes_on_where_it_broke() {
    let flaws = Flaws {
        last_modified: Some("Thu, 01 Jan 2026 12:00:00 GMT"),
        ..Flaws::default()
    };
    let broken = broken_with("release.bin", flaws).await;
    broken.completes_with(flaws).await;
    assert_eq!(broken.server.starts().last(), Some(&(BROKE_AT as u64)));
}

/// Nothing says that the server still has the file the first bytes are of.
#[tokio::test]
async fn a_file_nothing_confirms_starts_over() {
    let broken = broken_with(
        "release.bin",
        Flaws {
            inverted: true,
            ..Flaws::default()
        },
    )
    .await;
    broken.completes_with(Flaws::default()).await;
    assert_eq!(broken.server.starts().last(), Some(&0));
}

#[test]
fn a_continuation_needs_a_matching_validator_or_a_checksum() {
    let transfer = |etag: Option<&str>, date: Option<&str>| rd_db::TransferMetadata {
        total_bytes: Some(SIZE as u64),
        etag: etag.map(str::to_owned),
        last_modified: date.map(str::to_owned),
        chunks: Vec::new(),
    };
    let nothing = transfer(None, None);
    assert!(!continuation_proven(false, &nothing, None, None));
    assert!(!continuation_proven(
        false,
        &nothing,
        Some("\"a\""),
        Some("d")
    ));
    assert!(continuation_proven(true, &nothing, None, None));
    let etag = transfer(Some("\"a\""), None);
    assert!(continuation_proven(false, &etag, Some("\"a\""), None));
    assert!(!continuation_proven(false, &etag, Some("\"b\""), None));
    assert!(!continuation_proven(false, &etag, None, Some("d")));
    // A weak one says that the content is equivalent, not that its bytes are the same.
    let weak = transfer(Some("W/\"a\""), None);
    assert!(!continuation_proven(false, &weak, Some("W/\"a\""), None));
    let date = transfer(None, Some("d"));
    assert!(continuation_proven(false, &date, None, Some("d")));
    assert!(!continuation_proven(false, &date, None, Some("e")));
}

/// One chunk has an ordinary checkpoint, the other only what a broken connection left: that one
/// begins again, and the first goes on as it always did.
#[tokio::test]
async fn a_kept_chunk_beside_a_checkpoint_begins_again() {
    const QUARTER: u64 = HALF / 2;
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let file = &files[0];
    let (checked, kept) = (ChunkId::new(), ChunkId::new());
    let chunk = |id, start, end| rd_db::PersistedChunk {
        id,
        start,
        end: Some(end),
        committed: start,
    };
    let total = SIZE as u64;
    let chunks = vec![chunk(checked, 0, HALF), chunk(kept, HALF, total)];
    database
        .prepare_transfer(file.id, Some(total), None, None, chunks)
        .await
        .expect("plan");
    for (id, committed) in [(checked, QUARTER), (kept, HALF + QUARTER)] {
        database
            .checkpoint_chunk(id, committed)
            .await
            .expect("checkpoint");
    }
    let staging = folder.join(".rdownloader");
    std::fs::create_dir_all(&staging).expect("staging");
    let part = staging.join(format!("{}.part", file.id));
    let mut bytes = server.payload.to_vec();
    bytes[usize::try_from(QUARTER).expect("fits")..].fill(0);
    std::fs::write(&part, bytes).expect("part");
    rd_files::note_kept(&part, &kept.to_string(), HALF + QUARTER)
        .await
        .expect("note");

    scheduler.resume(file.id).await.expect("resume");
    until(&database, file.id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
    let starts = server.starts();
    assert!(
        starts.contains(&QUARTER) && starts.contains(&HALF),
        "{starts:?}"
    );
    assert!(!starts.contains(&(HALF + QUARTER)), "{starts:?}");
}

/// The link's own deadline has passed; the server still hands the file out.
#[tokio::test]
async fn an_expired_link_does_not_stop_what_broke() {
    let flaws = Flaws {
        etag: Some("first"),
        ..Flaws::default()
    };
    let broken = broken_with("release.bin?Expires=1704070800", flaws).await;
    broken.completes_with(flaws).await;
}

/// The note, and one a stop left half written, go with the download's partial file.
#[tokio::test]
async fn the_note_goes_with_a_reset_and_with_the_download() {
    for removed in [false, true] {
        let broken = broken().await;
        // A reset download starts at once; it finds nothing to fetch.
        broken
            .server
            .gone
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let part = broken
            .folder
            .join(".rdownloader")
            .join(format!("{}.part", broken.file.id));
        let notes = rd_files::kept_notes(&part);
        assert!(notes[0].exists(), "nothing was noted");
        std::fs::write(&notes[1], b"half").expect("a half written note");
        if removed {
            broken.scheduler.remove(broken.file.id).await
        } else {
            broken.scheduler.reset(broken.file.id, false).await
        }
        .expect("reset or removal");
        assert!(!part.exists());
        assert!(notes.iter().all(|note| !note.exists()), "a note stayed");
    }
}

/// Axis A of the recovery matrix for `scheduler.after_kept_note`: the note is there, the row
/// counts nothing, and the next start fetches the file from its first byte.
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_crash_between_the_note_and_the_row_starts_over() {
    let guard = rd_core::failpoint::FailpointGuard::once("scheduler.after_kept_note");
    let mut broken = broken().await;
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);
    let part = broken
        .folder
        .join(".rdownloader")
        .join(format!("{}.part", broken.file.id));
    assert!(rd_files::kept_notes(&part)[0].exists());
    let stopped = row(&broken.database, broken.file.id).await;
    assert_eq!(stopped.committed_bytes.get(), 0);

    broken.scheduler.shutdown().await.expect("shutdown");
    let directory = broken.folder.ancestors().nth(2).expect("the test's folder");
    broken.scheduler = crate::common::start(directory, &broken.database, 3).await;
    broken.scheduler.storage_recovery_finished().await;
    broken
        .completes_with(Flaws {
            etag: Some("first"),
            ..Flaws::default()
        })
        .await;
    assert_eq!(broken.server.starts().last(), Some(&0));
}

/// The same address, or the one a link resolves to now, names another version.
#[tokio::test]
async fn a_file_with_another_etag_starts_over() {
    let broken = broken().await;
    broken
        .completes_with(Flaws {
            etag: Some("second"),
            ..Flaws::default()
        })
        .await;
}

#[tokio::test]
async fn a_server_that_no_longer_serves_parts_is_asked_for_the_whole_file() {
    let broken = broken().await;
    broken
        .completes_with(Flaws {
            etag: Some("first"),
            no_ranges: true,
            ..Flaws::default()
        })
        .await;
}

/// Its answer to the probe promised parts, its answer to the resume is something else.
#[tokio::test]
async fn a_server_that_refuses_the_resume_is_asked_from_the_start() {
    for inside in [Inside::TheWholeFile, Inside::APage, Inside::Forbidden] {
        let broken = broken().await;
        broken
            .completes_with(Flaws {
                etag: Some("first"),
                inside,
                ..Flaws::default()
            })
            .await;
    }
}

/// Progress of an ordinary checkpoint is not given up: the download waits for the person.
#[tokio::test]
async fn progress_of_a_checkpoint_is_kept_where_it_cannot_go_on() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let part = half_loaded(&database, &files[0], &folder, &server.payload).await;
    rd_testkit::lock(&server.flaws).no_ranges = true;
    scheduler.resume(files[0].id).await.expect("resume");
    until(&database, files[0].id, DownloadState::Blocked).await;
    assert_eq!(
        row(&database, files[0].id).await.committed_bytes.get(),
        HALF
    );
    assert!(part.exists());
}
