//! What Sonarr and Radarr learn when a download fails, waits or is taken away (RD-1400-06).

use rd_core::{DownloadState, Failure, FailureKind};

use crate::{
    common,
    compat_shared_category::{HASH, add_nzb, add_torrent, call, harness, request, sab},
};

/// Every file of the only job gone for good: the job leaves the queue as failed, and the history
/// says why, so the client looks for another release instead of waiting for this one.
#[tokio::test]
async fn a_job_whose_articles_are_gone_is_failed_with_the_reason() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let nzo_id = add_nzb(&harness, "Damaged.Show.S01E01", "-100").await;
    for file in harness.database.list_downloads().await.expect("files") {
        for state in [DownloadState::Resolving, DownloadState::Downloading] {
            harness
                .database
                .transition_download(file.id, state)
                .await
                .expect("transition");
        }
        let failure = Failure::coded(
            FailureKind::Permanent,
            "usenet.segments_missing_no_par2",
            "4 segment(s) were unavailable on every server",
        );
        harness
            .database
            .record_failure(file.id, failure, None)
            .await
            .expect("failure");
    }

    let queue = sab(&harness, "mode=queue").await;
    assert_eq!(queue["queue"]["noofslots"], 0, "{queue}");
    let history = sab(&harness, "mode=history").await;
    let slot = &history["history"]["slots"][0];
    assert_eq!(slot["nzo_id"], nzo_id, "{history}");
    assert_eq!(slot["status"], "Failed", "{history}");
    assert_eq!(
        slot["fail_message"], "4 segment(s) were unavailable on every server",
        "{history}"
    );
}

#[tokio::test]
async fn a_paused_queue_says_so() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    add_nzb(&harness, "Waiting.Show.S01E01", "-100").await;
    let queue = sab(&harness, "mode=queue").await;
    assert_eq!(queue["queue"]["paused"], false, "{queue}");

    harness
        .scheduler
        .pause_queue_until_resumed()
        .await
        .expect("paused");

    let queue = sab(&harness, "mode=queue").await;
    assert_eq!(queue["queue"]["paused"], true, "{queue}");
    assert_eq!(queue["queue"]["status"], "Paused", "{queue}");
}

/// `deleteFiles=true` takes what an unfinished download wrote; without it the data stays.
#[tokio::test]
async fn deleting_an_unfinished_torrent_with_its_files_takes_what_it_wrote() {
    for delete_files in [true, false] {
        let directory = tempfile::tempdir().expect("tempdir");
        let harness = harness(directory.path()).await;
        let package = add_torrent(&harness).await;
        let folder = harness
            .database
            .get_package(package)
            .await
            .expect("read")
            .expect("package")
            .destination;
        let name = &harness
            .database
            .downloads_for_package(package)
            .await
            .expect("files")[0]
            .file_name;
        let stem = std::path::Path::new(name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("stem");
        std::fs::create_dir_all(&folder).expect("folder");
        let partial = std::path::Path::new(&folder).join(format!("{stem}.part"));
        std::fs::write(&partial, b"half").expect("partial data");

        let form = format!("hashes={HASH}&deleteFiles={delete_files}").into_bytes();
        let (status, _, body) = common::send_text(
            &harness.router,
            request(
                "POST",
                "/api/v2/torrents/delete",
                Some("application/x-www-form-urlencoded"),
                form,
            ),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        let left = call(
            &harness,
            request("GET", "/api/v2/torrents/info", None, Vec::new()),
        )
        .await;
        assert_eq!(left.as_array().map(Vec::len), Some(0), "{left}");
        assert_eq!(
            partial.exists(),
            !delete_files,
            "deleteFiles={delete_files}"
        );
    }
}
