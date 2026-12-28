//! What one pass over a watched folder looks at (RD-1630-01).

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{HotFolderConfig, HotFolderExecutor, HotFolderId, ImportMode};

use super::Scanner;
use crate::{HotFolderIntake, IntakeSink};

struct NoSink;

#[async_trait]
impl IntakeSink for NoSink {
    async fn submit(&self, _intake: HotFolderIntake) -> Result<()> {
        Ok(())
    }
}

/// A recursive folder keeps what it handled in `processed` and `failed` below itself, for good.
/// A pass used to list all of it again to pass over every file.
#[tokio::test]
async fn a_recursive_pass_does_not_list_what_was_handled_before() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = dunce::canonicalize(directory.path()).expect("root");
    let processed = root.join("processed");
    let failed = root.join("failed");
    // A folder of the same name elsewhere is a folder like any other.
    let incoming = root.join("incoming").join("processed");
    for folder in [&processed, &failed, &incoming] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    for index in 0..500 {
        for folder in [&processed, &failed] {
            std::fs::write(folder.join(format!("{index}.nzb")), b"<nzb/>").expect("handled");
        }
    }
    let new = [root.join("first.nzb"), incoming.join("second.nzb")];
    for path in &new {
        std::fs::write(path, b"<nzb/>").expect("new file");
    }

    let mut imported = HashSet::new();
    let scanner = Scanner {
        config: HotFolderConfig {
            id: HotFolderId::new(),
            name: "test".to_owned(),
            executor: HotFolderExecutor::Daemon,
            path: root.to_string_lossy().into_owned(),
            recursive: true,
            category_id: None,
            import_mode: ImportMode::Review,
            start_containers: false,
            processed_path: "processed".to_owned(),
            failed_path: "failed".to_owned(),
            enabled: true,
        },
        root: root.clone(),
        processed,
        failed,
        sink: Arc::new(NoSink),
        stability: Duration::ZERO,
        observed: HashMap::new(),
        imported: &mut imported,
    };
    let begun = std::time::Instant::now();
    let mut files = scanner.files().await.expect("files");
    println!(
        "RD-1630-01: a pass with 1000 handled files looks at {} files in {:?}",
        files.len(),
        begun.elapsed()
    );
    files.sort();
    let mut expected = new.to_vec();
    expected.sort();
    assert!(
        files == expected,
        "{} files looked at, 2 are new",
        files.len()
    );
}
