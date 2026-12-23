//! What the queue's actions on a long list read (RD-1630-01): a thousand rows cost no whole
//! table and no read a row where the answer is the same for all of them. The number of reads is
//! asserted; the time is printed for the job file and nothing is asserted about it.

use crate::{capture_queue::controlling_agent, common, download_list::package_of};

use axum::http::StatusCode;
use common::{parked_harness, post_json, post_with_bearer, statements_of};
use rd_core::DownloadState;
use serde_json::json;

const ROWS: usize = 1_000;
/// Fewer, for the count is all that matters here: every removal also settles the package anew,
/// which reads its other rows and took a minute for a thousand.
const REMOVED: usize = 100;

/// The reads of every file of one package, whole rows.
fn package_lists(reads: &common::Statements) -> usize {
    reads
        .0
        .iter()
        .map(|sql| sql.to_ascii_lowercase())
        .filter(|sql| sql.starts_with("select") && sql.contains("where downloads.package_id = ?"))
        .count()
}

/// "Remove the failed ones" over a long package: the package list and the download list
/// are read to decide, and not again for every file. The files' own data still goes.
#[tokio::test]
async fn removing_many_failed_files_reads_the_lists_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let rows = package_of(&harness, directory.path(), "Failed.List", REMOVED).await;
    for id in &rows {
        harness
            .database
            .transition_download(*id, DownloadState::Cancelled)
            .await
            .expect("cancelled");
    }
    let folder = directory.path().join("Failed.List");
    std::fs::create_dir_all(&folder).expect("folder");
    let fragment = folder.join("7.f137.bin.part");
    std::fs::write(&fragment, b"partial").expect("fragment");
    let stranger = folder.join("notes.txt");
    std::fs::write(&stranger, b"mine").expect("somebody's file");

    let begun = std::time::Instant::now();
    let ((status, body), reads) = statements_of(post_json(
        &harness.router,
        "/api/v1/packages/clear",
        json!({ "scope": "failed" }),
    ))
    .await;
    let elapsed = begun.elapsed();
    let [packages, downloads] = ["packages", "downloads"].map(|table| reads.whole_table(table));
    let lists = package_lists(&reads);
    println!(
        "RD-1630-01: {REMOVED} failed files removed in {elapsed:?}; package list read {packages} \
         times, download list {downloads}, one package's files {lists}, reads {}",
        reads.selects()
    );

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 1, "{body}");
    assert!(!fragment.exists(), "an unfinished file's fragment goes");
    assert!(stranger.exists(), "a file no row names stays");
    let left = harness.database.list_downloads().await.expect("list");
    assert!(left.is_empty(), "{} rows are left", left.len());
    // Once for the choice, once under the removal's own check.
    assert_eq!([packages, downloads], [2, 2], "not once a file");
    assert_eq!(lists, 0, "no file reads the others of its package");
}

/// "Pause all" and "resume all" in the tray: the list is read once and the files move together.
#[tokio::test]
async fn the_tray_pauses_and_resumes_a_thousand_files_without_a_read_each() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let bearer = controlling_agent(&harness.database).await;
    package_of(&harness, directory.path(), "Tray.List", ROWS).await;

    for (action, state) in [
        ("resume", DownloadState::Queued),
        ("pause", DownloadState::Paused),
    ] {
        let begun = std::time::Instant::now();
        let ((status, body), reads) = statements_of(post_with_bearer(
            &harness.router,
            &format!("/api/v1/capture/queue/{action}"),
            &bearer,
            json!({}),
        ))
        .await;
        println!(
            "RD-1630-01: tray {action} of {ROWS} files in {:?}, reads {}",
            begun.elapsed(),
            reads.selects()
        );
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["files"], ROWS, "{action}: {body}");
        let rows = harness.database.list_downloads().await.expect("list");
        assert!(rows.iter().all(|row| row.state == state), "{action}");
        assert!(
            reads.selects() < 50,
            "{action}: {} reads for {ROWS} files",
            reads.selects()
        );
    }
}

/// The policy the seeding supervision asks for once a seed and pass: it reads the category of
/// that seed's package, not every package and every category.
#[tokio::test]
async fn the_policies_of_a_thousand_seeds_read_no_whole_list() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let category = seeding_category(&harness.database, directory.path()).await;
    let mut seeds = Vec::with_capacity(ROWS);
    for package in 0..100 {
        // Every tenth package has no category and follows the global settings.
        let category = (package % 10 != 0).then_some(category);
        let package = harness
            .database
            .create_package(rd_db::NewPackage {
                id: rd_core::PackageId::new(),
                name: format!("seeds {package}"),
                destination: directory
                    .path()
                    .join(package.to_string())
                    .to_string_lossy()
                    .into_owned(),
                category_id: category,
                priority: Some(rd_core::DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        for index in 0..ROWS / 100 {
            let row = rd_db::NewDownload {
                kind: rd_core::DownloadKind::Torrent,
                ..crate::download_list::paused_row(package.id, index)
            };
            let row = harness.database.create_download(row).await.expect("row");
            seeds.push((row.id, category.is_some()));
        }
    }

    let torrent = &harness.state.queue.torrent;
    let begun = std::time::Instant::now();
    let (policies, reads) = statements_of(async {
        let mut policies = Vec::with_capacity(seeds.len());
        for (id, _) in &seeds {
            policies.push(torrent.effective_policy(*id).await);
        }
        policies
    })
    .await;
    let [packages, categories] = ["packages", "categories"].map(|table| reads.whole_table(table));
    println!(
        "RD-1630-01: policies of {ROWS} seeds in {:?}; package list read {packages} times, \
         category list {categories}, reads {}",
        begun.elapsed(),
        reads.selects()
    );

    for ((id, from_category), policy) in seeds.iter().zip(&policies) {
        let expected = if *from_category {
            rd_core::PolicySource::Category
        } else {
            rd_core::PolicySource::Global
        };
        assert_eq!(policy.ratio_source, expected, "{id}");
    }
    assert_eq!([packages, categories], [0, 0], "not once a seed");
}

/// A category with a ratio of its own.
async fn seeding_category(
    database: &rd_db::Database,
    directory: &std::path::Path,
) -> rd_core::CategoryId {
    let root = database
        .create_storage_root(
            rd_core::StorageRootId::new(),
            rd_db::NewStorageRoot {
                name: "Seeds".to_owned(),
                path: directory.to_string_lossy().into_owned(),
                is_default: false,
                minimum_free_bytes: None,
            },
        )
        .await
        .expect("root");
    let category = database
        .create_category(rd_db::NewCategory {
            name: "Seeds".to_owned(),
            color: "#38BDF8".to_owned(),
            storage_root_id: root.id,
            relative_path: "seeds".to_owned(),
            is_default: false,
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
        .expect("category");
    let mut policy = rd_core::SeedingPolicyOverride::default();
    policy.set_ratio(Some(2.5));
    database
        .set_category_seeding_policy(category.id, Some(policy))
        .await
        .expect("policy");
    category.id
}
