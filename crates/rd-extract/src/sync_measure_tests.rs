//! What the sync before the deletion costs (RD-1650-25). Not a check: it is run by hand, on the
//! drive in question, and prints its figures.
//!
//! ```bash
//! RD_MEASURE_DIR=/mnt/hdd/scratch cargo test -p rd-extract --lib sync_measure_tests -- \
//!     --ignored --nocapture --test-threads 1
//! ```
//!
//! `cargo test`, because nextest ends a test after five minutes, and one at a time, because they
//! share the drive. It needs about 4.5 GB there and removes them. The database is in the system's
//! temporary folder, so its own writes to that drive are not part of the figures.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use rd_core::PackageState;
use serde_json::json;
use zip::{CompressionMethod, write::SimpleFileOptions};

use crate::{
    ExtractionTrigger,
    sync_job::{Disk, DiskSync},
    tests::extraction_inner,
    unpack_subfolder_tests::{database_with, seed_archives},
};

/// The pipeline as it was before: nothing is synced.
struct NoSync;

impl DiskSync for NoSync {
    fn file(&self, _path: &Path) -> std::io::Result<()> {
        Ok(())
    }

    fn folder(&self, _path: &Path) -> std::io::Result<()> {
        Ok(())
    }
}

/// `files` files of `bytes` each in one ZIP, stored, with content no drive can shorten.
fn write_archive(path: &Path, files: usize, bytes: usize) {
    const BLOCK: usize = 1024 * 1024;
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let block: Vec<u8> = std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()
    })
    .take(BLOCK / 8)
    .flatten()
    .collect();
    let file = std::fs::File::create(path).expect("archive");
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::with_capacity(BLOCK, file));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for number in 0..files {
        zip.start_file(format!("{:02}/{number:05}.bin", number % 50), stored)
            .expect("member");
        let mut left = bytes;
        while left > 0 {
            let part = left.min(BLOCK);
            zip.write_all(&block[..part]).expect("content");
            left -= part;
        }
    }
    zip.finish().expect("archive").flush().expect("archive");
}

/// How long the pipeline takes to unpack the archive and delete it.
async fn measured(root: &Path, files: usize, bytes: usize, disk: Arc<dyn DiskSync>) -> Duration {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "delete" })).await;
    let on_drive = tempfile::tempdir_in(root).expect("folder on the drive");
    let folder = on_drive.path().join("dl");
    let package = seed_archives(&database, &folder, None, &[("a.zip", Vec::new())]).await;
    let archive = folder.join("a.zip");
    write_archive(&archive, files, bytes);
    settle(&archive);
    let mut inner = extraction_inner(&database, temp.path());
    Arc::get_mut(&mut inner).expect("nobody else has it").disk = disk;

    let started = Instant::now();
    crate::package_job::run_package(&inner, package, ExtractionTrigger::Auto)
        .await
        .expect("the pipeline");
    let took = started.elapsed();

    let package = database.get_package(package).await.expect("package");
    assert_eq!(package.expect("package").state, PackageState::Completed);
    assert!(!archive.exists(), "the archive is deleted");
    // What this pass left in memory is not to slow down the next one.
    settle(&folder);
    took
}

/// Writes out what the system still holds of `path` and everything below it.
fn settle(path: &Path) {
    let mut pending: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).expect("folder") {
                pending.push(entry.expect("entry").path());
            }
            Disk.folder(&path).expect("folder");
        } else {
            Disk.file(&path).expect("file");
        }
    }
}

async fn compare(name: &str, files: usize, bytes: usize) {
    let root = std::env::var_os("RD_MEASURE_DIR").expect("RD_MEASURE_DIR names the folder");
    let root = PathBuf::from(root);
    for round in 1..=3 {
        let before = measured(&root, files, bytes, Arc::new(NoSync)).await;
        let after = measured(&root, files, bytes, Arc::new(Disk)).await;
        println!(
            "{name}, round {round}: without sync {:.1} s, with sync {:.1} s",
            before.as_secs_f64(),
            after.as_secs_f64()
        );
    }
}

#[tokio::test]
#[ignore = "measures a drive; needs RD_MEASURE_DIR and about 4.5 GB there"]
async fn two_gigabytes_in_four_files() {
    compare("4 files of 512 MiB", 4, 512 * 1024 * 1024).await;
}

#[tokio::test]
#[ignore = "measures a drive; needs RD_MEASURE_DIR"]
async fn five_thousand_small_files() {
    compare("5000 files of 16 KiB", 5000, 16 * 1024).await;
}
