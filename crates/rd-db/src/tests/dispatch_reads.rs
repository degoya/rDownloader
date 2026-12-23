//! The scheduler's narrow reads (RD-1560-20): each one query, each answering what the whole rows
//! would have said.

use std::collections::HashMap;

use rd_core::{
    DownloadFigures, DownloadId, DownloadKind, DownloadPriority, DownloadState, DownloadWindow,
    PackageId, SignedDuration, StorageRootId, Timestamp,
};

use super::{SELECTION, download_batches::package, nightly};
use crate::{Database, NewCategory, NewDownload, NewPackage, NewStorageRoot};

async fn package_in(
    database: &Database,
    directory: &std::path::Path,
    name: &str,
    category_id: Option<rd_core::CategoryId>,
) -> PackageId {
    let id = PackageId::new();
    database
        .create_package(NewPackage {
            id,
            name: name.to_owned(),
            destination: directory.join(name).to_string_lossy().into_owned(),
            category_id,
            priority: Some(DownloadPriority::default()),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    id
}

pub(super) async fn category(
    database: &Database,
    directory: &std::path::Path,
) -> rd_core::CategoryId {
    let root = database
        .create_storage_root(
            StorageRootId::new(),
            NewStorageRoot {
                name: "Downloads".to_owned(),
                path: directory.to_string_lossy().into_owned(),
                is_default: true,
                minimum_free_bytes: None,
            },
        )
        .await
        .expect("root")
        .id;
    database
        .create_category(NewCategory {
            name: "Night".to_owned(),
            color: "#38BDF8".to_owned(),
            storage_root_id: root,
            relative_path: "night".to_owned(),
            is_default: true,
            selectable: true,
            postprocess_level: None,
            script: None,
            cleanup_extensions: None,
            recursive_unpack: None,
            unpack_to_subfolder: None,
            unwrap_package_folder: None,
            direct_unpack: None,
            malware_scan: None,
            sfv_verify: None,
            safe_postproc: None,
            delete_par2: None,
            upload_enabled: None,
            upload_remote: None,
        })
        .await
        .expect("category")
        .id
}

/// A package's gate is what its row and its category's say: the package's own window wins, a
/// package without one follows its category, and an id without a row is left out.
#[tokio::test]
async fn a_package_gate_says_what_the_package_and_its_category_say() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let night = category(&database, directory.path()).await;
    assert!(
        database
            .set_category_download_window(night, Some(nightly(false)))
            .await
            .expect("category window")
    );
    let inherits = package_in(&database, directory.path(), "inherits", Some(night)).await;
    let own = package_in(&database, directory.path(), "own", Some(night)).await;
    assert!(
        database
            .set_package_download_window(own, Some(DownloadWindow::default()))
            .await
            .expect("own window")
    );
    let later = package_in(&database, directory.path(), "later", None).await;
    let at = Timestamp::now() + SignedDuration::from_hours(1);
    assert!(
        database
            .set_package_start_after(later, Some(at))
            .await
            .expect("not before")
    );

    let gates: HashMap<PackageId, crate::dispatch_reads::PackageGate> = database
        .package_gates(&[inherits, own, later, PackageId::new()])
        .await
        .expect("gates")
        .into_iter()
        .map(|gate| (gate.id, gate))
        .collect();
    assert_eq!(gates.len(), 3, "the unknown id has no gate");
    assert_eq!(gates[&inherits].download_window, Some(nightly(false)));
    assert_eq!(
        gates[&own].download_window,
        Some(DownloadWindow::default()),
        "its own setting wins over the category's as a whole"
    );
    assert_eq!(gates[&later].download_window, None);
    for (id, gate) in &gates {
        let package = database
            .get_package(*id)
            .await
            .expect("read")
            .expect("there");
        assert_eq!(gate.destination, package.destination);
        assert_eq!(gate.start_after, package.start_after);
    }
    assert!(database.package_gates(&[]).await.expect("none").is_empty());
}

/// The figures and the window's view of a few rows are what the whole rows say, one query each.
#[tokio::test]
async fn the_narrow_rows_say_what_the_whole_rows_say() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let (_, rows) = package(
        &database,
        directory.path(),
        "narrow",
        DownloadPriority::Normal,
        3,
    )
    .await;
    database
        .transition_download(rows[1], DownloadState::Resolving)
        .await
        .expect("resolving");
    database
        .set_download_progress(rows[1], 400, Some(1_000))
        .await
        .expect("progress");

    let asked = [rows[1], rows[2], DownloadId::new()];
    let figures: HashMap<DownloadId, DownloadFigures> = database
        .download_figures_of(&asked)
        .await
        .expect("figures")
        .into_iter()
        .map(|figures| (figures.id, figures))
        .collect();
    let files = database.window_files(&asked).await.expect("window files");
    assert_eq!(figures.len(), 2);
    assert_eq!(files.len(), 2);
    for file in files {
        let whole = database
            .get_download(file.id)
            .await
            .expect("read")
            .expect("there");
        assert_eq!(figures[&file.id], DownloadFigures::from(&whole));
        assert_eq!(file.package_id, whole.package_id);
        assert_eq!(file.kind, whole.kind);
        assert_eq!(file.state, whole.state);
        assert_eq!(file.total_bytes, whole.total_bytes);
        assert_eq!(file.source, whole.source);
    }
    assert!(
        database
            .download_figures_of(&[])
            .await
            .expect("none")
            .is_empty()
    );
}

/// A storage root's files by their package's destination and their state, in one query, and
/// every destination once.
#[tokio::test]
async fn the_files_at_a_destination_are_read_by_destination_and_state() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let (first, first_rows) = package(
        &database,
        directory.path(),
        "a",
        DownloadPriority::Normal,
        2,
    )
    .await;
    package(
        &database,
        directory.path(),
        "b",
        DownloadPriority::Normal,
        2,
    )
    .await;
    database
        .transition_download(first_rows[0], DownloadState::Paused)
        .await
        .expect("paused");
    let destination = database
        .get_package(first)
        .await
        .expect("read")
        .expect("there")
        .destination;

    let mut destinations = database
        .package_destination_list()
        .await
        .expect("destinations");
    destinations.sort();
    assert_eq!(destinations.len(), 2, "{destinations:?}");
    assert!(destinations.contains(&destination));

    let queued = database
        .download_figures_at(std::slice::from_ref(&destination), &[DownloadState::Queued])
        .await
        .expect("at");
    assert_eq!(
        queued.iter().map(|figures| figures.id).collect::<Vec<_>>(),
        [first_rows[1]],
        "the other package's rows and the paused one are not read"
    );
    assert!(
        database
            .download_figures_at(&[], &[DownloadState::Queued])
            .await
            .expect("none")
            .is_empty()
    );
}

/// While every counted place is taken, the pass reads the startable rows of the kinds that may
/// still start, and nothing of the others.
#[tokio::test]
async fn the_startable_rows_of_some_kinds_leave_the_others_out() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let (package_id, _) = package(
        &database,
        directory.path(),
        "http",
        DownloadPriority::Normal,
        3,
    )
    .await;
    let recording = database
        .create_download(NewDownload {
            id: DownloadId::new(),
            package_id,
            source: "https://example.test/live".parse().expect("URL"),
            file_name: "live.ts".to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: SELECTION,
            initial_state: DownloadState::Queued,
            kind: DownloadKind::Record,
            media: None,
            remote_credential_id: None,
            replay: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("recording")
        .id;

    let beside = database
        .startable_downloads_of_kinds(&[DownloadKind::Record, DownloadKind::Usenet])
        .await
        .expect("beside");
    assert_eq!(
        beside.iter().map(|file| file.id).collect::<Vec<_>>(),
        [recording]
    );
    assert!(
        database
            .startable_downloads_of_kinds(&[])
            .await
            .expect("none")
            .is_empty()
    );
}
