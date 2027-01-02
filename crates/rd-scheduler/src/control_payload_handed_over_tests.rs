//! What goes and what stays when an application takes away a finished torrent it handed over
//! (RD-1780-01). Every listed file of the test metadata is four bytes long.

use std::path::{Path, PathBuf};

use rd_core::{DownloadFile, DownloadKind, DownloadState};

use super::super::tests::{complete_as, torrent_state, write};
use crate::{FileSpec, PackageSpec, SchedulerHandle, control::tests::paused_package_of};

/// A paused torrent of `paths` in a scheduler of its own; the row, and its package folder.
async fn torrent(directory: &Path, paths: &[&[&str]]) -> (SchedulerHandle, DownloadFile, PathBuf) {
    let (scheduler, file, destination) = paused_package_of(directory, DownloadKind::Torrent).await;
    scheduler
        .database
        .set_download_torrent_state(file.id, torrent_state(paths))
        .await
        .expect("torrent state");
    (scheduler, file, destination)
}

#[tokio::test]
async fn only_what_the_torrent_wrote_goes() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, folder) = torrent(
        temporary.path(),
        &[
            &["Season", "a.mkv"],
            &["Season", "changed.mkv"],
            &["Season", "moved.mkv"],
            &["..", "outside.mkv"],
        ],
    )
    .await;
    complete_as(&scheduler, &file, "Release").await;
    let season = folder.join("Season");
    let outside = folder.parent().expect("parent").join("outside.mkv");
    write(&season.join("a.mkv"), b"aaaa").await;
    // Another length than the torrent's: somebody put it there, or changed it.
    write(&season.join("changed.mkv"), b"somebody else's").await;
    write(&season.join("subtitles.srt"), b"added by hand").await;
    write(&outside, b"oooo").await;

    scheduler
        .discard_handed_over(file.id)
        .await
        .expect("discard");

    assert!(!season.join("a.mkv").exists(), "the torrent's file stayed");
    assert!(season.join("changed.mkv").exists(), "a changed file went");
    assert!(season.join("subtitles.srt").exists(), "an added file went");
    assert!(outside.exists(), "a file outside the package folder went");
}

/// A link in the torrent's place is not followed and not taken, and a folder that leads out of
/// the package is not entered.
#[cfg(unix)]
#[tokio::test]
async fn links_stay_with_what_they_lead_to() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, folder) =
        torrent(temporary.path(), &[&["link.mkv"], &["Linked", "b.mkv"]]).await;
    complete_as(&scheduler, &file, "Release").await;
    let elsewhere = temporary.path().join("library");
    write(&elsewhere.join("a.mkv"), b"aaaa").await;
    write(&elsewhere.join("b.mkv"), b"bbbb").await;
    tokio::fs::create_dir_all(&folder).await.expect("folder");
    tokio::fs::symlink(elsewhere.join("a.mkv"), folder.join("link.mkv"))
        .await
        .expect("link");
    tokio::fs::symlink(&elsewhere, folder.join("Linked"))
        .await
        .expect("linked folder");

    scheduler
        .discard_handed_over(file.id)
        .await
        .expect("discard");

    assert!(folder.join("link.mkv").is_symlink(), "the link went");
    assert!(elsewhere.join("a.mkv").exists(), "the link was followed");
    assert!(elsewhere.join("b.mkv").exists(), "the folder was entered");
}

/// Sonarr and Radarr import by a hard link where they can: the library keeps the data.
#[cfg(unix)]
#[tokio::test]
async fn a_hard_link_in_the_library_keeps_the_data() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, folder) = torrent(temporary.path(), &[&["a.mkv"]]).await;
    complete_as(&scheduler, &file, "Release").await;
    write(&folder.join("a.mkv"), b"aaaa").await;
    let library = temporary.path().join("library.mkv");
    tokio::fs::hard_link(folder.join("a.mkv"), &library)
        .await
        .expect("hard link");

    scheduler
        .discard_handed_over(file.id)
        .await
        .expect("discard");

    assert!(!folder.join("a.mkv").exists());
    assert_eq!(tokio::fs::read(&library).await.expect("library"), b"aaaa");
}

/// Two torrents with the same file in one folder: while the other one is there, loading or
/// finished, the file stays.
#[tokio::test]
async fn a_file_another_torrent_has_as_well_stays() {
    for other_finished in [true, false] {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let (scheduler, file, folder) =
            torrent(temporary.path(), &[&["shared.mkv"], &["own.mkv"]]).await;
        complete_as(&scheduler, &file, "Release").await;
        let (package, files) = scheduler
            .enqueue_package(
                PackageSpec {
                    name: "Other".to_owned(),
                    destination: temporary.path().join("storage"),
                    category_id: None,
                    priority: None,
                    password: None,
                    start_paused: true,
                    postprocess_level: None,
                    script: None,
                    enrichment: Vec::new(),
                },
                vec![FileSpec {
                    source: "https://example.invalid/other.torrent"
                        .parse()
                        .expect("url"),
                    secret_fragment: None,
                    file_name: "other".to_owned(),
                    size: None,
                    account_id: None,
                    proxy_profile_id: None,
                    auth_profile: rd_core::AuthProfileSelection::Auto,
                    kind: DownloadKind::Torrent,
                    media: None,
                    remote_credential_id: None,
                    replay: None,
                    source_set: None,
                    mirror_group: None,
                    skipped: false,
                    enrichment: Vec::new(),
                }],
            )
            .await
            .expect("the other torrent");
        let other = files.first().expect("its row");
        // Its folder lies around this one's, and its file is the same one.
        let own_folder = folder
            .file_name()
            .and_then(|name| name.to_str())
            .expect("name")
            .to_owned();
        scheduler
            .database
            .update_packages(
                vec![package.id],
                rd_db::PackageChange {
                    category: Some(rd_db::CategoryAssignment {
                        category_id: None,
                        destinations: std::collections::HashMap::from([(
                            package.id,
                            temporary
                                .path()
                                .join("storage")
                                .to_string_lossy()
                                .into_owned(),
                        )]),
                    }),
                    ..Default::default()
                },
            )
            .await
            .expect("folder");
        scheduler
            .database
            .set_download_torrent_state(other.id, torrent_state(&[&[&own_folder, "shared.mkv"]]))
            .await
            .expect("torrent state");
        if other_finished {
            complete_as(&scheduler, other, "other").await;
        }
        write(&folder.join("shared.mkv"), b"ssss").await;
        write(&folder.join("own.mkv"), b"oooo").await;

        scheduler
            .discard_handed_over(file.id)
            .await
            .expect("discard");

        assert!(
            folder.join("shared.mkv").exists(),
            "the other torrent lost its file (finished: {other_finished})"
        );
        assert!(!folder.join("own.mkv").exists());
    }
}

#[tokio::test]
async fn a_torrent_that_is_not_over_gives_up_nothing() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, folder) = torrent(temporary.path(), &[&["a.mkv"]]).await;
    write(&folder.join("a.mkv"), b"aaaa").await;
    scheduler
        .discard_handed_over(file.id)
        .await
        .expect_err("a paused torrent");

    for state in [DownloadState::Downloading, DownloadState::Seeding] {
        scheduler
            .database
            .transition_download(file.id, state)
            .await
            .expect("transition");
    }
    scheduler
        .discard_handed_over(file.id)
        .await
        .expect_err("a seeding torrent");
    assert!(folder.join("a.mkv").exists());
}
