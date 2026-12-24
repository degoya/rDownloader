//! RD-1650-05: "move" deletes only what is the package's own, on each of the three ways out.
//! What is unfinished is neither uploaded nor deleted, and a package that shares its folder with
//! another one is copied, also when the other one came while the upload ran. rclone's half is
//! `rclone_move_tests`.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{PackageId, PackageState, PostprocessState};
use rd_db::{Database, NewPackage};

use crate::{
    ExtractionService, ExtractionTrigger, ObjectUpload, ObjectUploader, PluginStepJob,
    PluginStepOutcome, PluginStepRunner, StorageUpload, StorageUploader, UploadReport,
    tests::seed_completed_file,
    upload_step_tests::{config, settled, upload_rows},
};

const PLUGIN: &str = "plugin:taking/https://dav.example/in";
const OBJECTS: &str = "object-storage:0199aa00-0000-7000-8000-000000000001/media";
/// What the interface translates.
const KEPT_SHARED: &str = "postprocess.upload_kept_shared";

/// What the package itself brought, below its folder.
pub(crate) const OWN: [&str; 2] = ["Extras/a.srt", "film.mkv"];
/// What "move" leaves alone, whoever it belongs to.
pub(crate) const UNFINISHED: [&str; 5] = [
    ".rd-x0199/half.mkv",
    ".rdownloader-0199/segment",
    ".rdownloader/0199.part",
    "Extras/half.part",
    "HALF.PART",
];

/// A finished package with the files [`OWN`] in the folder `dl`.
pub(crate) struct Moving {
    pub(crate) temp: tempfile::TempDir,
    pub(crate) database: Database,
    pub(crate) package: PackageId,
}

impl Moving {
    /// `settings` is given the temporary folder.
    pub(crate) async fn new(settings: impl FnOnce(&Path) -> serde_json::Value) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::open(temp.path().join("extract.sqlite"))
            .await
            .expect("database");
        database
            .set_setting("service.settings".to_owned(), settings(temp.path()))
            .await
            .expect("settings");
        let folder = temp.path().join("dl");
        write(&folder, &OWN);
        let package = add_package(&database, "own", &folder).await;
        seed_completed_file(&database, package, "film.mkv").await;
        Self {
            temp,
            database,
            package,
        }
    }

    pub(crate) fn folder(&self) -> PathBuf {
        self.temp.path().join("dl")
    }

    /// Runs the post-processing to its end and answers the upload step.
    pub(crate) async fn run(&self, service: ExtractionService) -> rd_core::PostprocessStep {
        self.run_to(service, PackageState::Completed).await
    }

    /// The same for a package that ends in `state`; its upload is done either way.
    pub(crate) async fn run_to(
        &self,
        service: ExtractionService,
        state: PackageState,
    ) -> rd_core::PostprocessStep {
        service
            .request(self.package, ExtractionTrigger::Manual)
            .await
            .expect("request");
        assert_eq!(settled(&self.database, self.package).await, state);
        service.shutdown().await;
        let mut rows = upload_rows(&self.database, self.package).await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].state, PostprocessState::Completed);
        rows.remove(0)
    }

    pub(crate) fn assert_there(&self, files: &[&str]) {
        for file in files {
            assert!(self.folder().join(file).is_file(), "{file} is gone");
        }
    }

    pub(crate) fn assert_own_gone(&self) {
        for file in OWN {
            assert!(!self.folder().join(file).exists(), "{file} is still there");
        }
    }
}

/// An index that says something else about [`OWN`]'s film, and an archive nobody can unpack.
pub(crate) const FAILURES: [(&str, &str, &str); 2] = [
    (
        "own.sfv",
        "film.mkv 00000000\n",
        "postprocess.upload_kept_check_failed",
    ),
    (
        "broken.zip",
        "no archive",
        "postprocess.upload_kept_unpack_failed",
    ),
];

impl Moving {
    /// Gives the package one more finished file.
    pub(crate) async fn add_file(&self, name: &str, content: &str) {
        std::fs::write(self.folder().join(name), content).expect("file");
        seed_completed_file(&self.database, self.package, name).await;
    }
}

/// What the upload step says when a failed plugin step made "move" a copy.
pub(crate) const KEPT_STEP_FAILED: &str = "postprocess.upload_kept_step_failed";

/// A plugin step that fails, as a checksum that does not match.
pub(crate) struct Failing;

#[async_trait]
impl PluginStepRunner for Failing {
    fn installed(&self, _plugin_id: &str) -> bool {
        true
    }

    async fn run(&self, _plugin_id: &str, _job: PluginStepJob<'_>) -> Result<PluginStepOutcome> {
        Ok(PluginStepOutcome::Failed {
            message: "film.mkv: wrong checksum".to_owned(),
        })
    }
}

impl Moving {
    /// Switches a plugin step on, which [`Failing`] runs.
    pub(crate) async fn add_step(&self) {
        let key = "service.settings";
        let mut settings = self
            .database
            .get_setting(key)
            .await
            .expect("read")
            .expect("settings");
        settings["plugin_steps"] = serde_json::json!(["019d0000-0000-7000-8000-00000000f00d"]);
        self.database
            .set_setting(key.to_owned(), settings)
            .await
            .expect("settings");
    }
}

pub(crate) fn write(folder: &Path, files: &[&str]) {
    for file in files {
        let path = folder.join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, file).expect("file");
    }
}

pub(crate) async fn add_package(database: &Database, name: &str, folder: &Path) -> PackageId {
    database
        .create_package(NewPackage {
            id: PackageId::new(),
            name: name.to_owned(),
            destination: folder.to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package")
        .id
}

/// The step says that the package was copied and names the other one.
pub(crate) fn assert_kept_for(step: &rd_core::PostprocessStep, other: &str) {
    assert_eq!(step.code.as_deref(), Some(KEPT_SHARED), "{step:?}");
    assert_eq!(
        step.params.get("package").map(String::as_str),
        Some(other),
        "{step:?}"
    );
}

/// A destination that confirms everything it is offered; with `arrives`, a package named
/// "newcomer" is added to that folder while the upload runs.
#[derive(Default)]
struct Taking {
    offered: Mutex<Vec<String>>,
    arrives: Option<(Database, PathBuf)>,
}

impl Taking {
    async fn take(&self, files: &[String]) -> Result<UploadReport> {
        self.offered
            .lock()
            .expect("offered")
            .extend(files.iter().cloned());
        if let Some((database, folder)) = &self.arrives {
            add_package(database, "newcomer", folder).await;
        }
        Ok(UploadReport::Verified {
            files: files.to_vec(),
        })
    }
}

#[async_trait]
impl StorageUploader for Taking {
    fn installed(&self, _plugin_id: &str) -> bool {
        true
    }

    async fn upload(&self, _plugin_id: &str, upload: StorageUpload<'_>) -> Result<UploadReport> {
        self.take(upload.files).await
    }
}

#[async_trait]
impl ObjectUploader for Taking {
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
        _destination: &str,
    ) -> Result<Result<Vec<String>, String>> {
        Ok(Ok(Vec::new()))
    }

    async fn upload(&self, _profile_id: &str, upload: ObjectUpload<'_>) -> Result<UploadReport> {
        self.take(upload.files).await
    }
}

async fn moving_to(remote: &str) -> Moving {
    Moving::new(|_| {
        serde_json::json!({
            "upload_enabled": true,
            "upload_remote": remote,
            "upload_mode": "move",
        })
    })
    .await
}

fn service(moving: &Moving, taking: &Arc<Taking>) -> ExtractionService {
    ExtractionService::start_with_plugins(
        moving.database.clone(),
        config(moving.temp.path()),
        None,
        Some(Arc::clone(taking) as Arc<dyn StorageUploader>),
        Some(Arc::clone(taking) as Arc<dyn ObjectUploader>),
    )
}

#[tokio::test]
async fn nothing_unfinished_is_offered_or_deleted() {
    for remote in [PLUGIN, OBJECTS] {
        let moving = moving_to(remote).await;
        write(&moving.folder(), &UNFINISHED);
        let taking = Arc::new(Taking::default());
        moving.run(service(&moving, &taking)).await;
        assert_eq!(*taking.offered.lock().expect("offered"), OWN, "{remote}");
        moving.assert_there(&UNFINISHED);
        moving.assert_own_gone();
    }
}

#[tokio::test]
async fn a_package_in_the_same_folder_keeps_its_files() {
    for remote in [PLUGIN, OBJECTS] {
        let moving = moving_to(remote).await;
        write(&moving.folder(), &UNFINISHED);
        write(&moving.folder(), &["other.mkv"]);
        add_package(&moving.database, "other", &moving.folder()).await;
        let step = moving
            .run(service(&moving, &Arc::new(Taking::default())))
            .await;
        moving.assert_there(&["other.mkv"]);
        moving.assert_there(&OWN);
        moving.assert_there(&UNFINISHED);
        assert_kept_for(&step, "other");
    }
}

#[tokio::test]
async fn a_package_that_comes_during_the_upload_keeps_its_files() {
    for remote in [PLUGIN, OBJECTS] {
        let moving = moving_to(remote).await;
        let taking = Arc::new(Taking {
            arrives: Some((moving.database.clone(), moving.folder())),
            ..Taking::default()
        });
        let step = moving.run(service(&moving, &taking)).await;
        moving.assert_there(&OWN);
        assert_kept_for(&step, "newcomer");
    }
}

/// The folder of the other package begins with the same name and is another one.
#[tokio::test]
async fn a_package_alone_in_its_folder_is_still_moved() {
    for remote in [PLUGIN, OBJECTS] {
        let moving = moving_to(remote).await;
        let beside = moving.temp.path().join("dl 2");
        write(&beside, &["other.mkv"]);
        add_package(&moving.database, "beside", &beside).await;
        let step = moving
            .run(service(&moving, &Arc::new(Taking::default())))
            .await;
        assert_eq!(
            step.code.as_deref(),
            Some(crate::upload_step::UPLOAD_VERIFIED_MOVED)
        );
        moving.assert_own_gone();
        assert!(!moving.folder().join("Extras").exists(), "emptied");
        assert!(beside.join("other.mkv").is_file());
    }
}

/// The local files may be the only good ones, or what a second try begins with.
#[tokio::test]
async fn a_package_that_failed_a_check_or_its_unpack_is_copied() {
    for (file, content, code) in FAILURES {
        for remote in [PLUGIN, OBJECTS] {
            let moving = moving_to(remote).await;
            moving.add_file(file, content).await;
            let taking = Arc::new(Taking::default());
            let step = moving
                .run_to(service(&moving, &taking), PackageState::Failed)
                .await;
            assert_eq!(step.code.as_deref(), Some(code), "{remote}: {step:?}");
            moving.assert_there(&OWN);
            moving.assert_there(&[file]);
            let offered = taking.offered.lock().expect("offered");
            assert!(offered.contains(&"film.mkv".to_owned()), "{offered:?}");
        }
    }
}

/// Two of the bundled steps compare checksums: the file may be the broken one.
#[tokio::test]
async fn a_package_a_plugin_step_failed_for_is_copied() {
    for remote in [PLUGIN, OBJECTS] {
        let moving = moving_to(remote).await;
        moving.add_step().await;
        let taking = Arc::new(Taking::default());
        let service = ExtractionService::start_with_plugins(
            moving.database.clone(),
            config(moving.temp.path()),
            Some(Arc::new(Failing)),
            Some(Arc::clone(&taking) as Arc<dyn StorageUploader>),
            Some(Arc::clone(&taking) as Arc<dyn ObjectUploader>),
        );
        let step = moving.run_to(service, PackageState::Failed).await;
        assert_eq!(step.code.as_deref(), Some(KEPT_STEP_FAILED), "{step:?}");
        moving.assert_there(&OWN);
        let offered = taking.offered.lock().expect("offered");
        assert_eq!(*offered, OWN, "{remote}");
    }
}
