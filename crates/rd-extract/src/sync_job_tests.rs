//! RD-1650-25: what a package's files were made from goes only once they are on the disk.
//!
//! A test cannot see the disk behind the system's memory. It puts [`Recorder`] in the disk's
//! place, which notes every sync with what the file held and which sources were gone by then.
//! So these cases prove that every file is synced, whole, before its source goes; that the system
//! and the drive keep what they acknowledged is not theirs to prove.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use rd_core::{PackageId, PackageState, PostprocessKind, PostprocessState};
use rd_db::Database;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{
    ExtractionTrigger, Inner,
    steps::{Outcome, checkpoint_coded, codes},
    sync_job::DiskSync,
    tests::{extraction_inner, seed_nested_package},
    unpack_same_names_tests::{names_in, read, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives},
    verify_tests::seed_usenet_package_with_a_broken_par2,
};

const SYNC_FAILED: &str = "postprocess.sync_failed";

/// One sync: the file with what it held, or a folder, and the sources that were gone by then.
pub(crate) struct Synced {
    pub(crate) path: PathBuf,
    pub(crate) content: Option<Vec<u8>>,
    gone: Vec<PathBuf>,
}

/// Stands in for the disk.
#[derive(Default)]
pub(crate) struct Recorder {
    sources: Vec<PathBuf>,
    /// The name of a file whose first sync fails. The next one succeeds, as the system answers.
    refuses: Option<&'static str>,
    /// Asks the service to stop with every file it syncs.
    stops: bool,
    token: OnceLock<CancellationToken>,
    synced: Mutex<Vec<Synced>>,
}

impl Recorder {
    /// Looks at each sync which of `sources` below `folder` are gone.
    pub(crate) fn of(folder: &Path, sources: &[&str]) -> Self {
        Self {
            sources: sources.iter().map(|name| folder.join(name)).collect(),
            ..Self::default()
        }
    }

    /// Fails the first sync of the file with this name.
    pub(crate) fn refusing(self, name: &'static str) -> Self {
        Self {
            refuses: Some(name),
            ..self
        }
    }

    pub(crate) fn synced(&self) -> std::sync::MutexGuard<'_, Vec<Synced>> {
        self.synced.lock().expect("the syncs")
    }

    fn note(&self, path: &Path, content: Option<Vec<u8>>) {
        let gone = self.sources.iter().filter(|path| !path.exists());
        let gone = gone.cloned().collect();
        self.synced().push(Synced {
            path: path.to_path_buf(),
            content,
            gone,
        });
    }

    /// The files and the folders synced while `source` was there, by their path below `folder`.
    pub(crate) fn before(&self, folder: &Path, source: &str) -> (Vec<String>, Vec<String>) {
        let source = folder.join(source);
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        for synced in self.synced().iter() {
            if synced.gone.contains(&source) {
                continue;
            }
            let below = synced.path.strip_prefix(folder).expect("in the package");
            let below = crate::plugin_step::relative_name(below);
            match synced.content {
                Some(_) => files.push(below),
                None => folders.push(below),
            }
        }
        files.sort();
        folders.sort();
        (files, folders)
    }
}

impl DiskSync for Recorder {
    fn file(&self, path: &Path) -> std::io::Result<()> {
        let first = !self.synced().iter().any(|synced| synced.path == path);
        self.note(path, Some(std::fs::read(path)?));
        if self.stops {
            self.token.get().expect("a token").cancel();
        }
        let refused = self
            .refuses
            .is_some_and(|name| path.file_name() == Some(name.as_ref()));
        if refused && first {
            return Err(std::io::Error::other("the drive is broken"));
        }
        Ok(())
    }

    fn folder(&self, path: &Path) -> std::io::Result<()> {
        self.note(path, None);
        Ok(())
    }
}

/// The pipeline with `disk` in the disk's place.
pub(crate) fn inner_with(database: &Database, temp: &Path, disk: Arc<Recorder>) -> Arc<Inner> {
    let mut inner = extraction_inner(database, temp);
    let _ = disk.token.set(inner.shutdown.clone());
    Arc::get_mut(&mut inner).expect("nobody else has it").disk = disk;
    inner
}

async fn run(database: &Database, temp: &Path, package: PackageId, disk: &Arc<Recorder>) {
    let inner = inner_with(database, temp, Arc::clone(disk));
    crate::package_job::run_package(&inner, package, ExtractionTrigger::Auto)
        .await
        .expect("the pipeline");
}

/// The state and the code of the package's steps of `kind`.
async fn steps(
    database: &Database,
    package: PackageId,
    kind: PostprocessKind,
) -> Vec<(PostprocessState, Option<String>)> {
    database
        .list_postprocess_steps(&package.to_string())
        .await
        .expect("steps")
        .into_iter()
        .filter(|step| step.kind == kind)
        .map(|step| (step.state, step.code))
        .collect()
}

async fn state(database: &Database, package: PackageId) -> PackageState {
    let package = database.get_package(package).await.expect("package");
    package.expect("the package").state
}

fn refused() -> Vec<(PostprocessState, Option<String>)> {
    vec![(PostprocessState::Failed, Some(SYNC_FAILED.to_owned()))]
}

#[tokio::test]
async fn every_file_and_then_every_folder_is_synced_before_the_archive_goes() {
    let archive = zip_of(&[("film.mkv", b"film"), ("Extras/extra.txt", b"extra")]);
    for (own_folder, files, folders) in [
        (false, ["Extras/extra.txt", "film.mkv"], vec!["", "Extras"]),
        (
            true,
            ["Film/Extras/extra.txt", "Film/film.mkv"],
            vec!["", "Film", "Film/Extras"],
        ),
    ] {
        let temp = tempfile::tempdir().expect("tempdir");
        let settings = json!({ "default_level": "delete", "unpack_to_subfolder": own_folder });
        let database = database_with(temp.path(), settings).await;
        let folder = temp.path().join("dl");
        let package =
            seed_archives(&database, &folder, None, &[("Film.zip", archive.clone())]).await;
        let disk = Arc::new(Recorder::of(&folder, &["Film.zip"]));

        run(&database, temp.path(), package, &disk).await;

        assert!(!folder.join("Film.zip").exists());
        let (synced, held_by) = disk.before(&folder, "Film.zip");
        assert_eq!(synced, files);
        assert_eq!(held_by, folders);
        assert_eq!(disk.synced().len(), files.len() + folders.len());
        let first_folder = disk.synced().iter().position(|one| one.content.is_none());
        assert_eq!(first_folder, Some(files.len()), "the folders come last");
        assert_eq!(state(&database, package).await, PackageState::Completed);
    }
}

#[tokio::test]
async fn nothing_is_synced_where_the_archive_stays() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "unpack" })).await;
    let folder = temp.path().join("dl");
    let archive = zip_of(&[("film.mkv", b"film"), ("film.nfo", b"info")]);
    let package = seed_archives(&database, &folder, None, &[("a.zip", archive)]).await;
    let disk = Arc::new(Recorder::of(&folder, &["a.zip"]));

    run(&database, temp.path(), package, &disk).await;

    // The clean-up took the `.nfo`, which nothing was made from.
    assert_eq!(names_in(&folder), ["a.zip", "film.mkv"]);
    assert!(disk.synced().is_empty());
}

/// An inner archive goes at every level, the outer one stays here: only what came out of the
/// inner one is synced.
#[tokio::test]
async fn what_an_inner_archive_held_is_synced_before_it_goes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "recursive_unpack": true })).await;
    let folder = temp.path().join("dl");
    let package = seed_nested_package(&database, &folder, 2).await;
    let disk = Arc::new(Recorder::of(&folder, &["level2.zip"]));

    run(&database, temp.path(), package, &disk).await;

    assert_eq!(names_in(&folder), ["level1.zip", "payload.txt"]);
    assert_eq!(
        disk.before(&folder, "level2.zip"),
        (vec!["payload.txt".to_owned()], vec![String::new()])
    );
}

/// The second archive's file needs no copy, because the first one's is the same. It is all that
/// is left of the second archive, too.
#[tokio::test]
async fn a_file_two_archives_hold_is_synced_for_both() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "delete" })).await;
    let folder = temp.path().join("dl");
    let archives = [
        ("a.zip", zip_of(&[("info.txt", b"info")])),
        ("b.zip", zip_of(&[("info.txt", b"info"), ("b.txt", b"b")])),
    ];
    let package = seed_archives(&database, &folder, None, &archives).await;
    let disk = Arc::new(Recorder::of(&folder, &["a.zip", "b.zip"]));

    run(&database, temp.path(), package, &disk).await;

    assert_eq!(names_in(&folder), ["b.txt", "info.txt"]);
    assert_eq!(disk.before(&folder, "a.zip").0, ["info.txt"]);
    assert_eq!(
        disk.before(&folder, "b.zip").0,
        ["b.txt", "info.txt", "info.txt"]
    );
}

#[tokio::test]
async fn a_sync_that_fails_keeps_the_archive_and_the_files_and_says_so() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "delete" })).await;
    let folder = temp.path().join("dl");
    let archives = [
        ("a.zip", zip_of(&[("film.mkv", b"film"), ("a.txt", b"a")])),
        ("b.zip", zip_of(&[("b.txt", b"b")])),
    ];
    let package = seed_archives(&database, &folder, None, &archives).await;
    let disk = Arc::new(Recorder::of(&folder, &["a.zip"]).refusing("film.mkv"));

    run(&database, temp.path(), package, &disk).await;

    assert_eq!(names_in(&folder), ["a.txt", "a.zip", "b.txt", "film.mkv"]);
    assert_eq!(read(&folder.join("film.mkv")), "film");
    let deleted = steps(&database, package, PostprocessKind::DeleteArchives).await;
    assert_eq!(deleted[..1], refused());
    assert_eq!(deleted[1].0, PostprocessState::Completed, "{deleted:?}");
    let unpacked = steps(&database, package, PostprocessKind::ExtractZip).await;
    assert!(
        unpacked
            .iter()
            .all(|(state, _)| *state == PostprocessState::Completed),
        "{unpacked:?}"
    );
}

/// A stop takes effect between two files. The archive is still there, and the next start unpacks
/// it again.
#[tokio::test]
async fn a_stop_while_files_are_synced_keeps_the_archive_for_the_next_start() {
    const FILES: usize = 40;
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "delete" })).await;
    let folder = temp.path().join("dl");
    let names: Vec<String> = (0..FILES)
        .map(|number| format!("{number:02}.txt"))
        .collect();
    let members: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), b"content".as_slice()))
        .collect();
    let package = seed_archives(&database, &folder, None, &[("a.zip", zip_of(&members))]).await;
    let disk = Arc::new(Recorder {
        stops: true,
        ..Recorder::of(&folder, &["a.zip"])
    });

    run(&database, temp.path(), package, &disk).await;

    assert!(folder.join("a.zip").exists());
    let synced = disk.synced().len();
    assert!(synced > 0 && synced < FILES, "{synced} syncs");
    assert_eq!(
        state(&database, package).await,
        PackageState::Postprocessing
    );
    let unpacked = steps(&database, package, PostprocessKind::ExtractZip).await;
    assert_eq!(unpacked[0].0, PostprocessState::Running);

    let next = Arc::new(Recorder::of(&folder, &["a.zip"]));
    run(&database, temp.path(), package, &next).await;

    assert_eq!(names_in(&folder), names);
    assert_eq!(next.before(&folder, "a.zip").0, names);
    assert_eq!(state(&database, package).await, PackageState::Completed);
}

/// A Usenet package whose PAR2 set repaired `film.mkv` beside `payload.zip`; both go at the end.
pub(crate) async fn repaired_package(temp: &Path) -> (Database, PackageId, PathBuf) {
    let settings = json!({ "default_level": "delete", "delete_par2": true });
    let database = database_with(temp, settings).await;
    let (package, folder) =
        seed_usenet_package_with_a_broken_par2(&database, &temp.join("usenet")).await;
    std::fs::write(folder.join("film.mkv"), b"repaired").expect("repaired file");
    // The set of the fixture cannot be read, and what a run finished before is not done again.
    let index = folder.join("release.par2");
    checkpoint_coded(
        &extraction_inner(&database, temp),
        &package.to_string(),
        PostprocessKind::Par2,
        &index.to_string_lossy(),
        PostprocessState::Completed,
        None,
        Outcome::new(
            codes::PAR2_REPAIRED,
            &[
                ("repaired", "true".to_owned()),
                ("damaged", "1".to_owned()),
                ("missing", "0".to_owned()),
            ],
            "repaired=true damaged=1 missing=0",
        ),
    )
    .await
    .expect("PAR2 step");
    (database, package, folder)
}

#[tokio::test]
async fn what_was_repaired_and_unpacked_is_synced_before_the_par2_files_go() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (database, package, folder) = repaired_package(temp.path()).await;
    let disk = Arc::new(Recorder::of(&folder, &["payload.zip", "release.par2"]));

    run(&database, temp.path(), package, &disk).await;

    assert_eq!(names_in(&folder), ["film.mkv", "payload.txt"]);
    assert_eq!(disk.before(&folder, "payload.zip").0, ["payload.txt"]);
    let (files, folders) = disk.before(&folder, "release.par2");
    assert!(files.contains(&"film.mkv".to_owned()), "{files:?}");
    assert!(files.contains(&"payload.txt".to_owned()), "{files:?}");
    assert!(folders.contains(&String::new()), "{folders:?}");
}

/// The next sync of the file succeeds, which says nothing about the bytes that were lost.
#[tokio::test]
async fn after_a_sync_that_failed_the_par2_files_stay_as_well() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (database, package, folder) = repaired_package(temp.path()).await;
    let disk = Arc::new(Recorder::of(&folder, &["payload.zip"]).refusing("payload.txt"));

    run(&database, temp.path(), package, &disk).await;

    assert_eq!(
        names_in(&folder),
        [
            "film.mkv",
            "payload.txt",
            "payload.zip",
            "release.par2",
            "release.vol000+01.par2"
        ]
    );
    for kind in [PostprocessKind::DeleteArchives, PostprocessKind::DeletePar2] {
        assert_eq!(steps(&database, package, kind).await, refused(), "{kind:?}");
    }
}

/// The clean-up can be told to take archives.
#[tokio::test]
async fn an_archive_the_clean_up_takes_goes_after_its_files_are_synced() {
    for refuses in [None, Some("film.mkv")] {
        let temp = tempfile::tempdir().expect("tempdir");
        let settings = json!({ "default_level": "unpack", "cleanup_extensions": ["zip", "nfo"] });
        let database = database_with(temp.path(), settings).await;
        let folder = temp.path().join("dl");
        let archive = zip_of(&[("film.mkv", b"film"), ("film.nfo", b"info")]);
        let package = seed_archives(&database, &folder, None, &[("a.zip", archive)]).await;
        let disk = Arc::new(Recorder {
            refuses,
            ..Recorder::of(&folder, &["a.zip"])
        });

        run(&database, temp.path(), package, &disk).await;

        assert_eq!(disk.before(&folder, "a.zip").0, ["film.mkv"]);
        let cleanup = steps(&database, package, PostprocessKind::Cleanup).await;
        if refuses.is_none() {
            assert_eq!(names_in(&folder), ["film.mkv"]);
            assert_eq!(cleanup[0].0, PostprocessState::Completed);
        } else {
            assert_eq!(names_in(&folder), ["a.zip", "film.mkv"]);
            assert_eq!(cleanup, refused());
        }
    }
}

/// A recording's segments, joined by a program that is not ours.
#[cfg(unix)]
#[tokio::test]
async fn a_joined_recording_is_synced_before_its_segments_go() {
    use std::os::unix::fs::PermissionsExt as _;

    for refuses in [None, Some("show.mkv")] {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = database_with(temp.path(), json!({})).await;
        let folder = temp.path().join("dl");
        std::fs::create_dir_all(&folder).expect("folder");
        let segments = ["show.part001.ts", "show.part002.ts"].map(|name| folder.join(name));
        for segment in &segments {
            std::fs::write(segment, b"segment").expect("segment");
        }
        let ffmpeg = temp.path().join("ffmpeg");
        std::fs::write(
            &ffmpeg,
            "#!/bin/sh\nfor arg in \"$@\"; do last=\"$arg\"; done\nprintf joined > \"$last\"\n",
        )
        .expect("stand-in");
        std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let disk = Arc::new(Recorder {
            refuses,
            ..Recorder::of(&folder, &["show.part001.ts"])
        });
        let package = PackageId::new();
        let owner = package.to_string();
        let context = crate::remux_job::RemuxContext {
            owner: &owner,
            directory: &folder,
            segments: segments.to_vec(),
            target: rd_core::RemuxTarget::Mkv,
            stem: "show".to_owned(),
            ffmpeg,
        };

        let inner = inner_with(&database, temp.path(), Arc::clone(&disk));
        crate::remux_job::run(&inner, &[], &context)
            .await
            .expect("the join");

        assert_eq!(disk.before(&folder, "show.part001.ts").0, ["show.mkv"]);
        assert_eq!(read(&folder.join("show.mkv")), "joined");
        let joined = steps(&database, package, PostprocessKind::Remux).await;
        if refuses.is_none() {
            assert_eq!(names_in(&folder), ["show.mkv"]);
            assert_eq!(joined[0].0, PostprocessState::Completed);
        } else {
            assert_eq!(
                names_in(&folder),
                ["show.mkv", "show.part001.ts", "show.part002.ts"]
            );
            assert_eq!(joined, refused());
        }
    }
}
