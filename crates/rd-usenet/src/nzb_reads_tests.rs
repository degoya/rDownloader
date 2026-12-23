//! RD-1630-01 -- what a file that ends reads of its NZB.
//!
//! Asking whether the file is its set's only one, whose file has its name already and how
//! damaged the set is loaded every file of the NZB with all its articles, once per file: the
//! cost of an NZB grew with the square of its files. The questions are counted queries now.

use std::path::{Path, PathBuf};

use rd_core::{DownloadFile, DownloadPriority, NzbFileStatus, NzbSegmentState, PackageId};
use rd_db::{Database, NewNzbFile, NewNzbImport, NewNzbSegment};
use rd_files::StorageRoot;
use rd_scheduler::{SchedulerConfig, SchedulerHandle};

use crate::{
    hopeless::{Ending, judge},
    nzb_reads::{NzbReads, take},
    placing::{Placing, put_in_place},
};

/// The articles of every file.
const ARTICLES: u32 = 5;

/// An NZB in a queue without a runner: the test ends the files itself.
struct Nzb {
    _directory: tempfile::TempDir,
    database: Database,
    scheduler: SchedulerHandle,
    package: PackageId,
    folder: PathBuf,
    staging: PathBuf,
    files: Vec<(DownloadFile, NzbFileStatus)>,
}

async fn nzb(count: usize) -> Nzb {
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = Database::open(directory.path().join("reads.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
        .await
        .expect("secret store");
    let scheduler = SchedulerHandle::start(
        database.clone(),
        SchedulerConfig::for_directory(directory.path().join("fallback")),
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    let files = (0..count)
        .map(|index| NewNzbFile {
            subject: format!("post {index}"),
            poster: "fixture".to_owned(),
            groups: vec!["alt.binaries.test".to_owned()],
            segments: (1..=ARTICLES)
                .map(|number| NewNzbSegment {
                    number,
                    bytes: 1_000,
                    message_id: format!("{index}-{number}@example.test"),
                })
                .collect(),
        })
        .collect();
    let import = database
        .add_nzb_import(NewNzbImport {
            name: "long.nzb".to_owned(),
            sha256: "e1".repeat(32),
            category_id: None,
            source: rd_core::IngressSource::Manual,
            priority: None,
            import_mode: rd_core::ImportMode::Enqueue,
            source_path: None,
            password: None,
            announce_arrival: true,
            files,
        })
        .await
        .expect("NZB import");
    let output = directory.path().join("output");
    // Paused, so the queue leaves the rows alone.
    let package = database
        .enqueue_nzb_import(import.id, output, DownloadPriority::Normal, true)
        .await
        .expect("queued");
    let root = StorageRoot::download_destination(&package.destination)
        .await
        .expect("folder");
    let staging = directory.path().join("staging");
    tokio::fs::create_dir_all(&staging).await.expect("staging");
    let mut files = Vec::with_capacity(count);
    for row in database
        .downloads_for_package(package.id)
        .await
        .expect("rows")
    {
        let id = row.nzb_file_id.expect("NZB file");
        let file = database.get_nzb_file(id).await.expect("read");
        files.push((row, file.expect("file")));
    }
    assert_eq!(files.len(), count);
    Nzb {
        _directory: directory,
        database,
        scheduler,
        package: package.id,
        folder: root.path().to_path_buf(),
        staging,
        files,
    }
}

impl Nzb {
    /// Assembles every file as `name` says, one after the other: the names they got and what
    /// that read.
    async fn put_all(&self, name: impl Fn(usize) -> String) -> (Vec<String>, NzbReads) {
        take();
        let begun = std::time::Instant::now();
        let mut names = Vec::with_capacity(self.files.len());
        for (index, (row, file)) in self.files.iter().enumerate() {
            let part = self.staging.join(format!("{}.part", file.id));
            tokio::fs::write(&part, content(index)).await.expect("part");
            let placing = Placing {
                queue: &self.scheduler,
                file: row,
            };
            let path = put_in_place(
                &self.database,
                Some(&placing),
                file,
                &part,
                &self.folder,
                &name(index),
            )
            .await
            .expect("placed")
            .expect("a path");
            assert_eq!(read(&path).await, content(index), "{}", path.display());
            assert_eq!(path.parent(), Some(self.folder.as_path()));
            names.push(crate::runner::file_name_of(&path).expect("name"));
        }
        let reads = take();
        // The figures RD-1630-01 records, before and after; nothing is asserted about time.
        println!(
            "{} files of {ARTICLES} articles placed: {:?}, {reads:?}",
            self.files.len(),
            begun.elapsed()
        );
        (names, reads)
    }
}

fn content(index: usize) -> String {
    format!("content {index}")
}

async fn read(path: &Path) -> String {
    tokio::fs::read_to_string(path).await.expect("file")
}

/// Two hundred files that end under names of their own: each asks once whether it is alone.
#[tokio::test]
async fn the_end_of_a_file_reads_no_article_of_the_others() {
    let nzb = nzb(200).await;
    let name = |index: usize| format!("{index:03}.bin");
    let (names, reads) = nzb.put_all(name).await;
    assert_eq!(names, (0..200).map(name).collect::<Vec<_>>());
    assert_eq!(reads.articles, 0, "loaded with the file that ended");
    assert_eq!(reads.questions, 200, "one question a file");
}

/// Files of one set under one name: whose file has it already is told without the articles, and
/// each gets the next number as before.
#[tokio::test]
async fn a_name_of_the_same_set_is_recognised_without_its_articles() {
    let nzb = nzb(40).await;
    let (names, reads) = nzb.put_all(|_| "twin.bin".to_owned()).await;
    let expected: Vec<_> = std::iter::once("twin.bin".to_owned())
        .chain((1..40).map(|number| format!("twin ({number}).bin")))
        .collect();
    assert_eq!(names, expected);
    assert_eq!(reads.articles, 0, "loaded with the file that ended");
    assert_eq!(reads.questions, 40 + 39, "alone, and whose name it is");
}

/// Every file has a hole, and each asks whether the set can still be repaired.
#[tokio::test]
async fn the_verdict_on_a_set_reads_no_article() {
    let nzb = nzb(100).await;
    for (_, file) in &nzb.files {
        nzb.database
            .set_nzb_segment_state(file.segments[0].id, NzbSegmentState::Failed, None)
            .await
            .expect("refused article");
    }
    take();
    let begun = std::time::Instant::now();
    for (row, file) in &nzb.files {
        let verdict = judge(
            &nzb.database,
            nzb.package,
            file.import_id,
            row.id,
            Ending::Holes,
        )
        .await
        .expect("verdict");
        assert!(verdict.is_none(), "no volume to count against");
    }
    let reads = take();
    println!(
        "{} verdicts: {:?}, {reads:?}",
        nzb.files.len(),
        begun.elapsed()
    );
    assert_eq!(reads.articles, 0, "loaded for a sum");
    assert_eq!(reads.questions, 100, "one question a file");
}

/// The counters see only what goes through `nzb_reads`, so nothing of the runner may load the
/// whole NZB past it.
#[test]
fn no_source_of_the_runner_loads_the_whole_nzb() {
    let root = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let mut looked_at = 0;
    for entry in std::fs::read_dir(Path::new(&root).join("src")).expect("sources") {
        let path = entry.expect("entry").path();
        let name = path.file_name().expect("name").to_string_lossy();
        if !name.ends_with(".rs") || name.contains("test") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("source");
        assert!(!source.contains("list_nzb_files("), "{name}");
        looked_at += 1;
    }
    assert!(looked_at > 10, "the sources are elsewhere: {looked_at}");
}
