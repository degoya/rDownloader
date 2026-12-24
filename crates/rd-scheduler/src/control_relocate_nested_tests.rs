//! RD-1660-02 — a package moves into its own folder or out of it, and the paths do not say so: a
//! link stands for the second way there, as a share or a drive that is mounted twice is one.
//!
//! A link is resolved to one path; a second mount is not, and a rename to it is refused as one to
//! another drive. That half is tested where it is decided, in `rd-files` (`same_place_tests.rs`,
//! `verified_move_tests.rs`): a mount needs rights a test does not have.

use std::path::{Path, PathBuf};

use rd_core::DownloadFile;

use super::same_folder_tests::{NAME, finished, move_to, names, point_at, two_ways};
use crate::{
    SchedulerHandle,
    common::row,
    pattern_server::{half_loaded, package, scheduler},
};

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    std::fs::write(path, content).expect("write");
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// A finished package that was unpacked, named by the link; and its folder by the other way.
async fn unpacked(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    directory: &Path,
) -> (DownloadFile, PathBuf) {
    let (real, link) = two_ways(directory);
    let (file, old) = finished(scheduler, database, &link).await;
    let folder = real.join("storage").join("release");
    assert_eq!(old, link.join("storage").join("release"));
    write(&folder.join("notes.txt"), "notes");
    write(&folder.join("Extras").join("film.mkv"), "film");
    (file, folder)
}

/// What a move that was stopped leaves in `to`: the finished copy of the file with the original
/// still there, and a part of the copy of a folder.
fn stopped_in(to: &Path, file: &DownloadFile) {
    write(&to.join(NAME), "payload");
    write(&to.join(format!(".{}.rdmove", file.id)), "pay");
    let folder = to.join(format!(".{}.rdmove", file.package_id));
    write(&folder.join("film.mkv"), "fi");
}

#[tokio::test]
async fn a_package_moves_into_its_own_folder_by_another_path() {
    for stopped in [false, true] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database) = scheduler(directory.path()).await;
        let (file, folder) = unpacked(&scheduler, &database, directory.path()).await;
        // The folder of the new category, with something in it that is nobody's.
        write(&folder.join("HD").join("mine.txt"), "a person's");
        let new = folder.join("HD").join("release");
        if stopped {
            stopped_in(&new, &file);
        }

        move_to(&scheduler, &database, &file, &new).await;

        assert_eq!(names(&new), ["Extras", "notes.txt", NAME]);
        assert_eq!(read(&new.join(NAME)), "payload");
        assert_eq!(read(&new.join("notes.txt")), "notes");
        assert_eq!(read(&new.join("Extras").join("film.mkv")), "film");
        assert_eq!(read(&folder.join("HD").join("mine.txt")), "a person's");
        assert_eq!(names(&folder), ["HD"], "stopped: {stopped}");
        assert_eq!(row(&database, file.id).await.file_name, NAME);
    }
}

#[tokio::test]
async fn a_package_moves_to_the_folder_around_its_own_by_another_path() {
    for stopped in [false, true] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database) = scheduler(directory.path()).await;
        let (file, folder) = unpacked(&scheduler, &database, directory.path()).await;
        // Its name is taken where it goes, by the folder it comes from.
        write(&folder.join("release").join("deep.txt"), "deep");
        let new = folder.parent().expect("the folder around").to_path_buf();
        if stopped {
            stopped_in(&new, &file);
        }

        move_to(&scheduler, &database, &file, &new).await;

        assert_eq!(
            names(&new),
            ["Extras", "notes.txt", "release (1)", NAME],
            "stopped: {stopped}"
        );
        assert_eq!(read(&new.join(NAME)), "payload");
        assert_eq!(read(&new.join("notes.txt")), "notes");
        assert_eq!(read(&new.join("Extras").join("film.mkv")), "film");
        assert_eq!(read(&new.join("release (1)").join("deep.txt")), "deep");
        assert_eq!(row(&database, file.id).await.file_name, NAME);
    }
}

/// The new folder is reached by a link that lies in the old one. Taken along, the link would be
/// gone from the path the row names, and with it every file of the package.
#[tokio::test]
async fn the_link_in_the_old_folder_that_leads_to_the_new_one_stays() {
    for way in ["way", "HD/way"] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database) = scheduler(directory.path()).await;
        let (file, folder) = unpacked(&scheduler, &database, directory.path()).await;
        let way = folder.join(way);
        link_elsewhere(directory.path(), &way);
        let new = way.join("release");

        move_to(&scheduler, &database, &file, &new).await;

        assert!(way.is_symlink(), "the way to the new folder was moved");
        assert_eq!(names(&new), ["Extras", "notes.txt", NAME]);
        assert_eq!(read(&new.join(NAME)), "payload");
    }
}

/// Makes `way` a link to the new folder `elsewhere` below `directory`.
fn link_elsewhere(directory: &Path, way: &Path) {
    let elsewhere = directory.join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("folder");
    std::fs::create_dir_all(way.parent().expect("a folder")).expect("folder");
    std::os::unix::fs::symlink(&elsewhere, way).expect("link");
}

/// RD-1660-11: the path of another package leads over a link in this one's folder, directly, in a
/// folder of it, or over a second link to that. The link stays; one that nobody needs goes along.
#[tokio::test]
async fn a_link_another_package_is_reached_by_stays() {
    for (way, over) in [("way", "way"), ("HD/way", "HD/way"), ("way", "../detour")] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database) = scheduler(directory.path()).await;
        let (first, folder) = unpacked(&scheduler, &database, directory.path()).await;
        link_elsewhere(directory.path(), &folder.join(way));
        let detour = folder.parent().expect("parent").join("detour");
        std::os::unix::fs::symlink(folder.join(way), &detour).expect("the second link");
        let unused = directory.path().join("unused");
        std::fs::create_dir(&unused).expect("folder");
        std::os::unix::fs::symlink(&unused, folder.join("nobody")).expect("link");
        let base = directory.path().join("base");
        let (second, _) = finished(&scheduler, &database, &base).await;
        let theirs = match over.strip_prefix("../") {
            Some(_) => detour.join("second"),
            None => folder.join(over).join("second"),
        };
        move_to(&scheduler, &database, &second, &theirs).await;
        let films = directory.path().join("films");

        move_to(&scheduler, &database, &first, &films).await;

        assert_eq!(read(&theirs.join(NAME)), "payload", "over {over}");
        assert_eq!(names(&films), ["Extras", "nobody", "notes.txt", NAME]);
        assert!(films.join("nobody").is_symlink(), "it went as a link");
        let stays = way.split('/').next().expect("a name");
        assert_eq!(names(&folder), [stays], "the way there alone stays");
    }
}

/// A folder of its own with another package in it keeps that package.
#[tokio::test]
async fn a_folder_with_another_package_in_it_stays() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (first, folder) = unpacked(&scheduler, &database, directory.path()).await;
    let base = directory.path().join("base");
    let (second, _) = finished(&scheduler, &database, &base).await;
    let theirs = folder.join("HD").join("second");
    move_to(&scheduler, &database, &second, &theirs).await;
    let films = directory.path().join("films");

    move_to(&scheduler, &database, &first, &films).await;

    assert_eq!(read(&theirs.join(NAME)), "payload");
    assert_eq!(read(&films.join(NAME)), "payload");
}

/// The partial file and its note, there and back; also when a stop came between the two.
#[tokio::test]
async fn a_partial_file_moves_into_its_own_folder_and_back_by_another_path() {
    for stopped in [false, true] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database) = scheduler(directory.path()).await;
        let (real, link) = two_ways(directory.path());
        let url = "http://127.0.0.1:9/release.bin".parse().expect("url");
        let (files, old) = package(&scheduler, &link, &[url]).await;
        let part = half_loaded(&database, &files[0], &old, &[7; 64]).await;
        let written = std::fs::read(&part).expect("part");
        write(&part.with_extension("plan"), "the plan");
        let around = real.join("storage").join("release");
        let inside = around.join("HD").join("release");
        let name = part.file_name().expect("name");
        let inner = inside.join(".rdownloader").join(name);
        if stopped {
            std::fs::create_dir_all(inner.parent().expect("staging")).expect("staging");
            std::fs::rename(part.with_extension("plan"), inner.with_extension("plan"))
                .expect("the note went first");
        }

        for (to, there, gone) in [(&inside, &inner, &part), (&old, &part, &inner)] {
            point_at(&database, &files[0], to).await;
            scheduler
                .fetch_checkpoint(&files[0])
                .await
                .expect("an attempt starts");
            move_to(&scheduler, &database, &files[0], to).await;
            assert_eq!(std::fs::read(there).expect("the partial file"), written);
            assert_eq!(read(&there.with_extension("plan")), "the plan");
            assert!(!gone.exists(), "a second one stayed");
        }
    }
}

/// Without a second way: directly into a folder of its own, and deeper.
#[tokio::test]
async fn an_ordinary_move_into_a_folder_inside_takes_the_file_along() {
    for below in ["films", "HD/films"] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database) = scheduler(directory.path()).await;
        let (file, folder) = finished(&scheduler, &database, directory.path()).await;
        let new = folder.join(below);

        move_to(&scheduler, &database, &file, &new).await;

        assert_eq!(names(&new), [NAME], "{below}");
        assert_eq!(read(&new.join(NAME)), "payload");
        assert_eq!(names(&folder).len(), 1, "{below}");
    }
}

/// An unpacked folder is copied to another drive, and nothing shows that anybody asked where
/// that is. `/dev/shm` is a file system of its own on every Linux.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unpacked_folder_goes_to_another_drive_as_before() {
    let directory = tempfile::tempdir().expect("temp");
    let other = tempfile::tempdir_in("/dev/shm").expect("a folder on the second file system");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, folder) = unpacked(&scheduler, &database, directory.path()).await;
    let new = other.path().join("films").join("release");

    move_to(&scheduler, &database, &file, &new).await;

    assert_eq!(names(&new), ["Extras", "notes.txt", NAME]);
    assert_eq!(names(&new.join("Extras")), ["film.mkv"]);
    assert_eq!(read(&new.join("Extras").join("film.mkv")), "film");
    assert!(!folder.exists(), "the original stayed");
}
