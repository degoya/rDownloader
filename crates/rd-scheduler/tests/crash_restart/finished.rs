//! A finished row for the move cases of `crash_restart.rs` (RD-1540-05): a category move or a
//! folder rename carries only a finished row's payload over file by file, through the verified
//! move and its storage history.

use std::path::Path;

use rd_core::{DownloadFile, DownloadState, PackageState};

/// Finishes the paused row in a settled package and puts its payload into `folder`.
pub(super) async fn with_payload(database: &rd_db::Database, file: &DownloadFile, folder: &Path) {
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        database
            .transition_download(file.id, state)
            .await
            .expect("finished");
    }
    // Settled last: a row's transition recomputes its package's state, and a package that only
    // waits for its post-processing holds the move back.
    database
        .set_package_state(file.package_id, PackageState::Completed, None, None, None)
        .await
        .expect("package settled");
    settling_was_answered(database, folder).await;
    tokio::fs::create_dir_all(folder)
        .await
        .expect("destination");
    tokio::fs::write(folder.join(&file.file_name), b"payload")
        .await
        .expect("payload");
}

/// Waits until the scheduler has answered the settling above. It carries on an outstanding move
/// when a package settles, on a task of its own; under load that ran after a case had recorded and
/// interrupted its own move and finished it, so "the unfinished move was forgotten". Events are
/// answered in their order: once the move of a second package, settled after the first, is
/// finished, the first one's event is behind.
async fn settling_was_answered(database: &rd_db::Database, folder: &Path) {
    let beside = |name: &str| folder.with_file_name(name).to_string_lossy().into_owned();
    let last = database
        .create_package(rd_db::NewPackage {
            id: rd_core::PackageId::new(),
            name: "Last".to_owned(),
            destination: beside("Last"),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("second package");
    database
        .rename_package_directory(last.id, "Last moved".to_owned(), beside("Last moved"))
        .await
        .expect("rename")
        .expect("second package");
    database
        .set_package_state(last.id, PackageState::Completed, None, None, None)
        .await
        .expect("second package settled");
    let answered = async {
        while database
            .package_previous_destination(last.id)
            .await
            .expect("previous destination")
            .is_some()
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(60), answered)
        .await
        .expect("the scheduler answers a settled package");
}
