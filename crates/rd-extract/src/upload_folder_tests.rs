//! RD-1650-22: every package has a folder of its own at the upload destination, with rclone and in
//! object storage. A later package of the same name takes the next free name, a repeated upload the
//! folder of the first one.

use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt as _,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{PackageId, PostprocessState, PostprocessStep};
use rd_db::Database;

use crate::{
    ExtractionService, ExtractionTrigger, ObjectUpload, ObjectUploader, UploadReport,
    tests::seed_completed_file,
    upload_shared_tests::{add_package, write},
    upload_step_tests::{config, idle, upload_rows},
};

pub(crate) const RCLONE: &str = "nas:films";
const OBJECTS: &str = "object-storage:0199aa00-0000-7000-8000-000000000001/media/films";

/// A stand-in for rclone whose remote is the folder `remote` beside it. With the file `unlisted` it
/// cannot list, with `offline` it sends nothing, and with `cut` it ends after the first file.
const KEEPS_A_REMOTE: &str = r#"#!/bin/sh
here=$(dirname "$0")
verb=$1
listed=no
while [ "$1" != "--" ]; do
    [ "$1" = "--files-from-raw" ] && listed=yes
    shift
done
if [ "$verb" = lsjson ]; then
    [ -e "$here/unlisted" ] && { echo "permission denied" >&2; exit 1; }
    folder="$here/remote/${2#*:}"
    [ -d "$folder" ] || exit 3
    separator=
    printf '['
    for entry in "$folder"/*/; do
        [ -d "$entry" ] || continue
        printf '%s{"Name":"%s","IsDir":true}' "$separator" "$(basename "$entry")"
        separator=,
    done
    printf ']'
    exit 0
fi
[ -e "$here/offline" ] && { echo "no route to host" >&2; exit 1; }
source=$2
target="$here/remote/${3#*:}"
mkdir -p "$target"
if [ -e "$here/cut" ]; then
    for file in "$source"/*; do cp "$file" "$target/"; break; done
    exit 1
fi
cp -R "$source/." "$target/"
if [ "$verb" = move ]; then
    [ "$listed" = yes ] || exit 1
    while IFS= read -r file; do rm "${source:?}/${file:?}"; done
fi
"#;

/// The two ways out, each with its destination in memory or on the disk.
pub(crate) struct Shelf {
    pub(crate) temp: tempfile::TempDir,
    pub(crate) database: Database,
    remote: &'static str,
    bucket: Arc<Bucket>,
}

/// Object storage as a map from the key to the content.
#[derive(Default)]
struct Bucket {
    objects: Mutex<BTreeMap<String, String>>,
    /// It refuses to be listed.
    unlisted: AtomicBool,
}

#[async_trait]
impl ObjectUploader for Bucket {
    async fn place(
        &self,
        _profile_id: &str,
        destination: &str,
    ) -> Result<Result<String, UploadReport>> {
        Ok(Ok(destination.to_owned()))
    }

    async fn folders(
        &self,
        _profile_id: &str,
        destination: &str,
    ) -> Result<Result<Vec<String>, String>> {
        if self.unlisted.load(Ordering::SeqCst) {
            return Ok(Err("access denied".to_owned()));
        }
        let objects = self.objects.lock().expect("objects");
        let below = objects.keys().filter_map(|key| {
            let (folder, _) = key
                .strip_prefix(destination)?
                .strip_prefix('/')?
                .split_once('/')?;
            Some(folder.to_owned())
        });
        Ok(Ok(below.collect()))
    }

    async fn upload(&self, _profile_id: &str, upload: ObjectUpload<'_>) -> Result<UploadReport> {
        for file in upload.files {
            let key = format!("{}/{}/{file}", upload.destination, upload.folder);
            let content = std::fs::read_to_string(upload.directory.join(file))?;
            self.objects.lock().expect("objects").insert(key, content);
        }
        Ok(UploadReport::Verified {
            files: upload.files.to_vec(),
        })
    }
}

impl Shelf {
    pub(crate) async fn new(remote: &'static str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let tool = temp.path().join("rclone");
        std::fs::write(&tool, KEEPS_A_REMOTE).expect("fake rclone");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let database = Database::open(temp.path().join("extract.sqlite"))
            .await
            .expect("database");
        database
            .set_setting(
                "service.settings".to_owned(),
                serde_json::json!({
                    "upload_enabled": true,
                    "upload_remote": remote,
                    "upload_mode": "move",
                    "rclone_executable": tool.to_string_lossy(),
                }),
            )
            .await
            .expect("settings");
        Self {
            temp,
            database,
            remote,
            bucket: Arc::default(),
        }
    }

    /// A finished package with one film in the local folder `folder`.
    pub(crate) async fn package(&self, name: &str, folder: &str, content: &str) -> PackageId {
        let id = add_package(&self.database, name, &self.temp.path().join(folder)).await;
        self.film(folder, content);
        seed_completed_file(&self.database, id, "film.mkv").await;
        id
    }

    fn film(&self, folder: &str, content: &str) {
        let folder = self.temp.path().join(folder);
        write(&folder, &["film.mkv"]);
        std::fs::write(folder.join("film.mkv"), content).expect("film");
    }

    /// Runs the package in a service of its own, as after a restart, and answers its upload step.
    async fn run(&self, package: PackageId) -> PostprocessStep {
        let service = self.service();
        service
            .request(package, ExtractionTrigger::Manual)
            .await
            .expect("request");
        self.step(service, package).await
    }

    /// Starts the service again after a stop and answers the upload step of a package it takes up.
    #[cfg(feature = "failpoints")]
    pub(crate) async fn resume(&self, package: PackageId) -> PostprocessStep {
        let service = self.service();
        service.recover().await.expect("recover");
        self.step(service, package).await
    }

    fn service(&self) -> ExtractionService {
        ExtractionService::start_with_plugins(
            self.database.clone(),
            config(self.temp.path()),
            None,
            None,
            Some(Arc::clone(&self.bucket) as Arc<dyn ObjectUploader>),
        )
    }

    async fn step(&self, service: ExtractionService, package: PackageId) -> PostprocessStep {
        idle(&service).await;
        service.shutdown().await;
        let mut rows = upload_rows(&self.database, package).await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.remove(0)
    }

    pub(crate) async fn upload(&self, package: PackageId) -> PostprocessStep {
        let step = self.run(package).await;
        assert_eq!(step.state, PostprocessState::Completed, "{step:?}");
        step
    }

    fn remote_folder(&self) -> PathBuf {
        self.temp.path().join("remote").join("films")
    }

    /// Puts a film into a folder of the destination that no package of ours knows of.
    fn put(&self, folder: &str, content: &str) {
        if self.remote == RCLONE {
            let folder = self.remote_folder().join(folder);
            std::fs::create_dir_all(&folder).expect("folder");
            std::fs::write(folder.join("film.mkv"), content).expect("film");
        } else {
            let key = format!("media/films/{folder}/film.mkv");
            let mut objects = self.bucket.objects.lock().expect("objects");
            objects.insert(key, content.to_owned());
        }
    }

    /// Every film at the destination, by the folder it is in.
    fn films(&self) -> Vec<(String, String)> {
        if self.remote == OBJECTS {
            let objects = self.bucket.objects.lock().expect("objects");
            let mut films: Vec<_> = objects
                .iter()
                .map(|(key, content)| {
                    let folder = key
                        .strip_prefix("media/films/")
                        .and_then(|rest| rest.strip_suffix("/film.mkv"))
                        .expect("a film below the prefix");
                    (folder.to_owned(), content.clone())
                })
                .collect();
            films.sort();
            return films;
        }
        let Ok(entries) = std::fs::read_dir(self.remote_folder()) else {
            return Vec::new();
        };
        let mut films: Vec<_> = entries
            .map(|entry| {
                let folder = entry.expect("entry");
                let content = std::fs::read_to_string(folder.path().join("film.mkv"));
                (
                    folder.file_name().to_string_lossy().into_owned(),
                    content.expect("film"),
                )
            })
            .collect();
        films.sort();
        films
    }

    pub(crate) fn assert_films(&self, expected: &[(&str, &str)]) {
        let films = self.films();
        let films: Vec<_> = films
            .iter()
            .map(|(folder, content)| (folder.as_str(), content.as_str()))
            .collect();
        assert_eq!(films, expected, "{}", self.remote);
    }

    fn flag(&self, name: &str, on: bool) {
        let path = self.temp.path().join(name);
        if on {
            std::fs::write(path, b"").expect("flag");
        } else {
            std::fs::remove_file(path).expect("flag");
        }
    }

    pub(crate) fn assert_local(&self, folder: &str, content: &str) {
        let film = self.temp.path().join(folder).join("film.mkv");
        assert_eq!(std::fs::read_to_string(film).expect("film"), content);
    }
}

/// "Move" is on: what the second one overwrote was the only copy of the first.
#[tokio::test]
async fn two_packages_of_one_name_both_arrive_whole() {
    for remote in [RCLONE, OBJECTS] {
        let shelf = Shelf::new(remote).await;
        let first = shelf.package("Release", "a", "first").await;
        let second = shelf.package("Release", "b", "second").await;
        // Names that differ in case alone are one folder on some destinations.
        let third = shelf.package("RELEASE", "c", "third").await;
        for package in [first, second, third] {
            shelf.upload(package).await;
        }
        shelf.assert_films(&[
            ("RELEASE (3)", "third"),
            ("Release", "first"),
            ("Release (2)", "second"),
        ]);
    }
}

#[tokio::test]
async fn a_repeated_upload_goes_into_the_folder_of_the_first() {
    for remote in [RCLONE, OBJECTS] {
        let shelf = Shelf::new(remote).await;
        let first = shelf.package("Release", "a", "first").await;
        let second = shelf.package("Release", "b", "second").await;
        shelf.upload(first).await;
        shelf.upload(second).await;

        shelf.film("b", "second again");
        shelf.upload(second).await;
        // Also under another name.
        let folder = shelf.temp.path().join("a").to_string_lossy().into_owned();
        shelf
            .database
            .rename_package_directory(first, "Renamed".to_owned(), folder)
            .await
            .expect("rename");
        shelf.film("a", "first again");
        shelf.upload(first).await;

        shelf.assert_films(&[("Release", "first again"), ("Release (2)", "second again")]);
    }
}

#[tokio::test]
async fn a_folder_somebody_else_made_is_left_alone() {
    for remote in [RCLONE, OBJECTS] {
        let shelf = Shelf::new(remote).await;
        shelf.put("release", "theirs");
        shelf.put("Release (2)", "theirs too");
        let package = shelf.package("Release", "a", "ours").await;
        shelf.upload(package).await;
        shelf.assert_films(&[
            ("Release (2)", "theirs too"),
            ("Release (3)", "ours"),
            ("release", "theirs"),
        ]);
    }
}

/// An upload that ended between two files goes on where it was, whoever came in between.
#[tokio::test]
async fn an_upload_cut_short_goes_on_in_its_folder() {
    let shelf = Shelf::new(RCLONE).await;
    let first = shelf.package("Release", "a", "first").await;
    write(&shelf.temp.path().join("a"), &["later.srt"]);
    shelf.flag("cut", true);
    let step = shelf.run(first).await;
    assert_eq!(step.state, PostprocessState::Failed, "{step:?}");
    shelf.flag("cut", false);
    let second = shelf.package("Release", "b", "second").await;
    shelf.upload(second).await;
    shelf.upload(first).await;
    shelf.assert_films(&[("Release", "first"), ("Release (2)", "second")]);
    assert!(shelf.remote_folder().join("Release/later.srt").is_file());
}

/// The folder is taken from before the first byte on, so nobody else gets it meanwhile.
#[tokio::test]
async fn a_folder_nothing_was_sent_to_yet_stays_the_packages() {
    let shelf = Shelf::new(RCLONE).await;
    let first = shelf.package("Release", "a", "first").await;
    shelf.flag("offline", true);
    let step = shelf.run(first).await;
    assert_eq!(step.state, PostprocessState::Failed, "{step:?}");
    shelf.flag("offline", false);
    let second = shelf.package("Release", "b", "second").await;
    let step = shelf.upload(second).await;
    assert_eq!(step.output_path.as_deref(), Some("nas:films/Release (2)"));
    shelf.upload(first).await;
    shelf.assert_films(&[("Release", "first"), ("Release (2)", "second")]);
}

/// A destination that cannot say what it holds is not an empty one.
#[tokio::test]
async fn nothing_is_sent_when_the_folders_cannot_be_listed() {
    for remote in [RCLONE, OBJECTS] {
        let shelf = Shelf::new(remote).await;
        shelf.put("Release", "theirs");
        let package = shelf.package("Release", "a", "ours").await;
        shelf.flag("unlisted", true);
        shelf.bucket.unlisted.store(true, Ordering::SeqCst);
        let step = shelf.run(package).await;
        assert_eq!(step.state, PostprocessState::Failed);
        assert_eq!(
            step.code.as_deref(),
            Some("postprocess.upload_folder_unknown"),
            "{step:?}"
        );
        assert!(step.params.contains_key("detail"), "{step:?}");
        shelf.assert_films(&[("Release", "theirs")]);
        shelf.assert_local("a", "ours");

        // Nothing was decided either: the next try finds the folder taken.
        shelf.flag("unlisted", false);
        shelf.bucket.unlisted.store(false, Ordering::SeqCst);
        let step = shelf.upload(package).await;
        shelf.assert_films(&[("Release", "theirs"), ("Release (2)", "ours")]);
        let output = step.output_path.expect("where it went");
        assert!(output.ends_with("films/Release (2)"), "{output}");
    }
}
