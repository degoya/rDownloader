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
    tokio::fs::create_dir_all(folder)
        .await
        .expect("destination");
    tokio::fs::write(folder.join(&file.file_name), b"payload")
        .await
        .expect("payload");
}
