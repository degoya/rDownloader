//! RD-1630-01 -- what a set that gets a folder of its own reads of the other packages.
//!
//! For every finished volume, and twice, all packages were read and the folder of each was
//! resolved on its disk, with the turn at the set's folder held: a hundred volumes beside two
//! thousand packages made four hundred thousand calls, and one network folder that hangs stopped
//! all of it. The volumes another package has are asked for together now, and only the folder of
//! a package that has a file of such a name is looked at.

use std::path::{Path, PathBuf};

use rd_core::{DownloadFile, DownloadId, DownloadKind, DownloadPriority, DownloadState, PackageId};
use rd_db::{Database, NewNzbFile, NewNzbImport, NewNzbSegment};

use crate::{SchedulerHandle, common::start, queue_reads::QueueRead};

/// A set of assembled volumes and the one that is just being put in place, which is the last.
struct Set {
    directory: tempfile::TempDir,
    database: Database,
    scheduler: SchedulerHandle,
    package: PackageId,
    folder: PathBuf,
    files: Vec<DownloadFile>,
}

fn volume(index: usize) -> String {
    format!("set.part{index:03}.rar")
}

async fn set(assembled: usize) -> Set {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("sets.sqlite3"))
        .await
        .expect("database");
    // Admits nothing: the rows stay as they are.
    let scheduler = start(directory.path(), &database, 0).await;
    let import = database
        .add_nzb_import(NewNzbImport {
            name: "set.nzb".to_owned(),
            sha256: "c3".repeat(32),
            category_id: None,
            source: rd_core::IngressSource::Manual,
            priority: None,
            import_mode: rd_core::ImportMode::Enqueue,
            source_path: None,
            password: None,
            announce_arrival: true,
            files: (0..=assembled)
                .map(|index| NewNzbFile {
                    subject: volume(index),
                    poster: "fixture".to_owned(),
                    groups: vec!["alt.binaries.test".to_owned()],
                    segments: vec![NewNzbSegment {
                        number: 1,
                        bytes: 1_000,
                        message_id: format!("{index}@example.test"),
                    }],
                })
                .collect(),
        })
        .await
        .expect("NZB import");
    let storage = directory.path().join("storage");
    let package = database
        .enqueue_nzb_import(import.id, storage, DownloadPriority::Normal, true)
        .await
        .expect("queued");
    tokio::fs::create_dir_all(&package.destination)
        .await
        .expect("folder");
    let folder = rd_files::resolved_folder(Path::new(&package.destination)).await;
    let rows = database.downloads_for_package(package.id).await;
    let mut files = rows.expect("rows");
    files.sort_by(|one, other| one.file_name.cmp(&other.file_name));
    assert_eq!(files.len(), assembled + 1);
    for (index, file) in files.iter().enumerate().take(assembled) {
        assert_eq!(file.file_name, volume(index));
        let path = folder.join(&file.file_name);
        tokio::fs::write(&path, content(index))
            .await
            .expect("volume");
        database
            .checkpoint_nzb_file_output(
                file.nzb_file_id.expect("NZB file"),
                path.to_string_lossy().into_owned(),
            )
            .await
            .expect("output");
    }
    Set {
        directory,
        database,
        scheduler,
        package: package.id,
        folder,
        files,
    }
}

impl Set {
    /// Another package that stores into `destination`, with a file of each of `names`.
    async fn neighbour(&self, destination: &Path, names: &[String]) {
        let id = PackageId::new();
        self.database
            .create_package(rd_db::NewPackage {
                id,
                name: "neighbour".to_owned(),
                destination: destination.to_string_lossy().into_owned(),
                category_id: None,
                priority: Some(DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        for name in names {
            self.database
                .create_download(rd_db::NewDownload {
                    id: DownloadId::new(),
                    package_id: id,
                    source: "https://files.example/volume".parse().expect("url"),
                    file_name: name.clone(),
                    total_bytes: None,
                    expected_checksum: None,
                    account_id: None,
                    proxy_profile_id: None,
                    auth_profile: rd_core::AuthProfileSelection::Auto,
                    initial_state: DownloadState::Paused,
                    kind: DownloadKind::Http,
                    media: None,
                    replay: None,
                    remote_credential_id: None,
                    mirror_group: None,
                    enrichment: Vec::new(),
                    secret_fragment: None,
                })
                .await
                .expect("download");
        }
    }

    /// Sends the set to a folder of its own: that folder, how often the other packages were
    /// read, and how many of their folders were resolved.
    async fn leaves(&self) -> (PathBuf, [usize; 2]) {
        self.scheduler.reads.take();
        let begun = std::time::Instant::now();
        let placing = self.files.last().expect("the file being placed");
        let to = self
            .scheduler
            .own_folder_for_set(placing, &self.folder)
            .await
            .expect("moved")
            .expect("a folder of its own");
        let reads = [QueueRead::Neighbours, QueueRead::NeighbourFolder]
            .map(|read| self.scheduler.reads.count(read));
        // The figure RD-1630-01 records, before and after; nothing is asserted about time.
        println!(
            "a set of {} volumes left: {:?}, reads and folders {reads:?}",
            self.files.len() - 1,
            begun.elapsed()
        );
        let package = self.database.get_package(self.package).await;
        let package = package.expect("read").expect("package");
        assert_eq!(Path::new(&package.destination), to);
        (to, reads)
    }

    /// Every volume is whole in `to`, and in the old folder only those at `shared` are left.
    async fn assert_moved(&self, to: &Path, shared: &[usize]) {
        for index in 0..self.files.len() - 1 {
            let moved = tokio::fs::read_to_string(to.join(volume(index))).await;
            assert_eq!(moved.expect("volume"), content(index));
            let old = tokio::fs::read_to_string(self.folder.join(volume(index))).await;
            assert_eq!(
                old.ok(),
                shared.contains(&index).then(|| content(index)),
                "{} in the old folder",
                volume(index)
            );
        }
    }
}

fn content(index: usize) -> String {
    format!("volume {index}")
}

/// Fifty volumes beside four hundred packages: what is read does not grow with either, and only
/// a package that shares the folder keeps its volume there.
#[tokio::test]
async fn a_set_that_leaves_reads_the_other_packages_once_and_not_per_volume() {
    let set = set(50).await;
    let elsewhere = set.directory.path().join("elsewhere");
    for index in 0..400 {
        set.neighbour(&elsewhere.join(index.to_string()), &[]).await;
    }
    // Shares the folder and one volume; the rest of its files say nothing about the set.
    let shared = [volume(7), "notes.txt".to_owned()];
    set.neighbour(&set.folder, &shared).await;
    // The same names in another folder: only that folder can be this one by another way.
    set.neighbour(&elsewhere, &[volume(3), volume(4)]).await;
    let (to, reads) = set.leaves().await;
    set.assert_moved(&to, &[7]).await;
    assert_eq!(
        reads,
        [2, 1],
        "once before the volumes are taken over and once before the old names go"
    );
}

/// A link to the folder is the folder: the package behind it keeps its volume.
#[cfg(unix)]
#[tokio::test]
async fn a_package_that_shares_the_folder_through_a_link_keeps_its_volume() {
    let set = set(3).await;
    let link = set.directory.path().join("link");
    std::os::unix::fs::symlink(&set.folder, &link).expect("link");
    set.neighbour(&link, &[volume(1)]).await;
    let (to, reads) = set.leaves().await;
    set.assert_moved(&to, &[1]).await;
    assert_eq!(reads, [2, 1], "the link is followed once");
}
