//! RD-1640-10 — a category whose folder is the one the package is in already, reached by another
//! path: no file may be taken for the copy of itself and removed. And what a move between two
//! folders still has to do.

use std::path::{Path, PathBuf};

use rd_core::{DownloadFile, DownloadState, PackageState};

use crate::{
    SchedulerHandle,
    common::row,
    pattern_server::{file_spec, package_of, scheduler},
};

pub(super) const NAME: &str = "release.bin";

/// A package below `base` whose one file finished, and its folder as `base` spells it.
pub(super) async fn finished(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    base: &Path,
) -> (DownloadFile, PathBuf) {
    let link = "http://127.0.0.1:9/release.bin".parse().expect("url");
    let (files, folder) = package_of(scheduler, base, vec![file_spec(NAME, &link)]).await;
    let file = files.into_iter().next().expect("one file");
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        database
            .transition_download(file.id, state)
            .await
            .expect("finish the file");
    }
    database
        .set_package_state(file.package_id, PackageState::Completed, None, None, None)
        .await
        .expect("package state");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join(NAME), b"payload").expect("payload");
    (file, folder)
}

/// Points the package of `file` at `to`, as a category change does.
pub(super) async fn point_at(database: &rd_db::Database, file: &DownloadFile, to: &Path) {
    let to = to.to_string_lossy().into_owned();
    database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(file.package_id, to)]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
}

/// Points the package at `to`, carries the move out and expects it to be over.
pub(super) async fn move_to(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    file: &DownloadFile,
    to: &Path,
) {
    point_at(database, file, to).await;
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the move");
    let recorded = database
        .package_previous_destination(file.package_id)
        .await
        .expect("previous destination");
    assert_eq!(recorded, None, "the move is still outstanding");
}

/// The names in `folder`, sorted.
pub(super) fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("the folder is there")
        .map(|entry| {
            let name = entry.expect("entry").file_name();
            name.to_string_lossy().into_owned()
        })
        .collect();
    names.sort();
    names
}

/// The folder `real` below `directory`, and a link to it.
#[cfg(unix)]
pub(super) fn two_ways(directory: &Path) -> (PathBuf, PathBuf) {
    let (real, link) = (directory.join("real"), directory.join("link"));
    std::fs::create_dir(&real).expect("folder");
    std::os::unix::fs::symlink(&real, &link).expect("link");
    (real, link)
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_file_survives_a_move_to_the_folder_it_is_in() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (real, link) = two_ways(directory.path());
    let (file, old) = finished(&scheduler, &database, &link).await;
    let new = real.join("storage").join("release");

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(names(&new), [NAME], "the only copy is gone");
    assert_eq!(std::fs::read(new.join(NAME)).expect("read"), b"payload");
    // And back to the other spelling.
    move_to(&scheduler, &database, &file, &old).await;
    assert_eq!(names(&new), [NAME]);
    assert_eq!(row(&database, file.id).await.file_name, NAME);
}

#[cfg(unix)]
#[tokio::test]
async fn an_unpacked_folder_keeps_its_name_in_a_move_to_the_folder_it_is_in() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (real, link) = two_ways(directory.path());
    let (file, old) = finished(&scheduler, &database, &link).await;
    // The cleanup after the unpack.
    std::fs::remove_file(old.join(NAME)).expect("archive");
    std::fs::create_dir(old.join("Extras")).expect("folder");
    std::fs::write(old.join("Extras").join("film.mkv"), b"film").expect("unpacked");
    let new = real.join("storage").join("release");

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(names(&new), ["Extras"]);
    let film = std::fs::read(new.join("Extras").join("film.mkv"));
    assert_eq!(film.expect("the unpacked file"), b"film");
}

/// The partial file is looked for by the move and, before it, by an attempt that starts.
#[cfg(unix)]
#[tokio::test]
async fn a_partial_file_and_its_note_survive_a_move_to_the_folder_they_are_in() {
    use crate::pattern_server::{half_loaded, package};

    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (real, link) = two_ways(directory.path());
    let url = "http://127.0.0.1:9/release.bin".parse().expect("url");
    let (files, old) = package(&scheduler, &link, &[url]).await;
    let part = half_loaded(&database, &files[0], &old, &[7; 64]).await;
    let note = part.with_extension("plan");
    std::fs::write(&note, b"the plan").expect("note");
    let written = std::fs::read(&part).expect("part");
    let new = real.join("storage").join("release");

    point_at(&database, &files[0], &new).await;
    scheduler
        .fetch_checkpoint(&files[0])
        .await
        .expect("an attempt starts");
    assert!(part.exists(), "the attempt starts from zero");
    move_to(&scheduler, &database, &files[0], &new).await;
    assert_eq!(std::fs::read(&part).expect("the partial file"), written);
    assert_eq!(std::fs::read(&note).expect("its note"), b"the plan");
}

/// The staging folder of an NZB is another one, with other names in it.
#[cfg(unix)]
#[tokio::test]
async fn a_partial_usenet_file_survives_a_move_to_the_folder_it_is_in() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (real, link) = two_ways(directory.path());
    let import = database
        .add_nzb_import(rd_db::NewNzbImport {
            name: "release.nzb".to_owned(),
            sha256: "c3".repeat(32),
            category_id: None,
            source: rd_core::IngressSource::Manual,
            priority: None,
            import_mode: rd_core::ImportMode::Enqueue,
            source_path: None,
            password: None,
            announce_arrival: true,
            files: vec![rd_db::NewNzbFile {
                subject: NAME.to_owned(),
                poster: "fixture".to_owned(),
                groups: vec!["alt.binaries.test".to_owned()],
                segments: vec![rd_db::NewNzbSegment {
                    number: 1,
                    bytes: 1_000,
                    message_id: "1@example.test".to_owned(),
                }],
            }],
        })
        .await
        .expect("NZB import");
    let priority = rd_core::DownloadPriority::Normal;
    let package = database
        .enqueue_nzb_import(import.id, link.clone(), priority, true)
        .await
        .expect("queued");
    let old = PathBuf::from(&package.destination);
    let files = database.downloads_for_package(package.id).await;
    let file = files.expect("rows").into_iter().next().expect("one file");
    let staging = old.join(format!(".rdownloader-{}", import.id));
    std::fs::create_dir_all(&staging).expect("staging");
    let part = staging.join(format!("{}.part", file.nzb_file_id.expect("NZB file")));
    std::fs::write(&part, b"articles").expect("part");
    let new = real.join(old.strip_prefix(&link).expect("below the link"));

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(std::fs::read(&part).expect("the partial file"), b"articles");
}

/// Two folders, and in the new one a link to the very file under its name: that is no copy.
#[cfg(unix)]
#[tokio::test]
async fn a_link_to_the_original_is_not_taken_for_its_copy() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, old) = finished(&scheduler, &database, directory.path()).await;
    let new = directory.path().join("films");
    std::fs::create_dir(&new).expect("folder");
    std::os::unix::fs::symlink(old.join(NAME), new.join(NAME)).expect("link");

    move_to(&scheduler, &database, &file, &new).await;
    let moved = new.join(row(&database, file.id).await.file_name);
    assert_eq!(
        std::fs::read(&moved).expect("the only copy is gone"),
        b"payload"
    );
    assert!(!moved.is_symlink(), "the row names a link to the old place");
}

#[tokio::test]
async fn a_move_to_another_folder_leaves_nothing_behind() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, old) = finished(&scheduler, &database, directory.path()).await;
    let new = directory.path().join("films");

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(names(&new), [NAME]);
    assert_eq!(std::fs::read(new.join(NAME)).expect("read"), b"payload");
    assert_eq!(row(&database, file.id).await.file_name, NAME);
    assert!(!old.exists(), "the original stayed");
}

/// What a stop between the copy and the removal of the original left.
#[tokio::test]
async fn a_resumed_move_with_a_true_copy_ends_with_one() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, old) = finished(&scheduler, &database, directory.path()).await;
    let new = directory.path().join("films");
    std::fs::create_dir(&new).expect("folder");
    std::fs::write(new.join(NAME), b"payload").expect("the copy");

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(names(&new), [NAME], "filed a second time");
    assert!(!old.exists(), "the original stayed");
}

/// The old and the new name are two hard links to one file: the old one goes, the content stays.
#[tokio::test]
async fn a_hard_link_under_the_new_name_keeps_the_content() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, old) = finished(&scheduler, &database, directory.path()).await;
    let new = directory.path().join("films");
    std::fs::create_dir(&new).expect("folder");
    std::fs::hard_link(old.join(NAME), new.join(NAME)).expect("hard link");

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(names(&new), [NAME]);
    assert_eq!(std::fs::read(new.join(NAME)).expect("read"), b"payload");
    assert_eq!(row(&database, file.id).await.file_name, NAME);
    assert!(!old.exists(), "the old name stayed");
}

/// The same for a partial file and its note.
#[tokio::test]
async fn a_hard_linked_partial_file_keeps_its_content_and_its_note() {
    use crate::pattern_server::{half_loaded, package};

    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let url = "http://127.0.0.1:9/release.bin".parse().expect("url");
    let (files, old) = package(&scheduler, directory.path(), &[url]).await;
    let part = half_loaded(&database, &files[0], &old, &[7; 64]).await;
    std::fs::write(part.with_extension("plan"), b"the plan").expect("note");
    let written = std::fs::read(&part).expect("part");
    let new = directory.path().join("films");
    let staging = new.join(".rdownloader");
    std::fs::create_dir_all(&staging).expect("staging");
    let moved = staging.join(part.file_name().expect("name"));
    for ending in ["part", "plan"] {
        std::fs::hard_link(part.with_extension(ending), moved.with_extension(ending))
            .expect("hard link");
    }

    move_to(&scheduler, &database, &files[0], &new).await;
    assert_eq!(std::fs::read(&moved).expect("the partial file"), written);
    let note = std::fs::read(moved.with_extension("plan"));
    assert_eq!(note.expect("its note"), b"the plan");
    assert!(!part.exists(), "the old name stayed");
}

/// A move that was stopped after the notes arrived and before their partial file did.
#[tokio::test]
async fn a_note_that_arrived_before_its_partial_file_stays() {
    use crate::pattern_server::{half_loaded, package};

    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let url = "http://127.0.0.1:9/release.bin".parse().expect("url");
    let (files, old) = package(&scheduler, directory.path(), &[url]).await;
    let part = half_loaded(&database, &files[0], &old, &[7; 64]).await;
    let new = directory.path().join("films");
    let staging = new.join(".rdownloader");
    std::fs::create_dir_all(&staging).expect("staging");
    let moved = staging.join(part.file_name().expect("name"));
    for ending in ["kept", "plan"] {
        std::fs::write(moved.with_extension(ending), ending).expect("note");
    }

    move_to(&scheduler, &database, &files[0], &new).await;
    assert!(moved.exists());
    for ending in ["kept", "plan"] {
        let note = std::fs::read_to_string(moved.with_extension(ending));
        assert_eq!(note.expect("the note"), ending);
    }
}

/// Windows finds a folder in whatever case it is asked for.
#[cfg(windows)]
#[tokio::test]
async fn a_finished_file_survives_a_move_to_its_folder_in_other_case() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, old) = finished(&scheduler, &database, directory.path()).await;
    let new = directory.path().join("STORAGE").join("Release");

    move_to(&scheduler, &database, &file, &new).await;
    assert_eq!(names(&old), [NAME], "the only copy is gone");
    assert_eq!(std::fs::read(old.join(NAME)).expect("read"), b"payload");
}
