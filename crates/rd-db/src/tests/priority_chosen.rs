//! Whether a priority was chosen travels from the LinkGrabber and an NZB import to the package
//! (RD-1590-06): only a named priority is chosen, a change made by hand is too.

use rd_core::{DownloadPriority, IngressSource};

use super::dropped_nzb;
use crate::{CollectorPackageChange, Database};

async fn grabber_package(
    database: &Database,
    url: &str,
    priority: Option<DownloadPriority>,
) -> rd_core::CollectorPackage {
    let (_, packages, _) = database
        .add_collector_batch(crate::NewCollectorBatch {
            package_hints: Vec::new(),
            mirror_hints: Vec::new(),
            source: IngressSource::Manual,
            source_label: None,
            package_name: None,
            password: None,
            passwords: Vec::new(),
            category_id: None,
            priority,
            urls: vec![url.parse().expect("URL")],
            providers: vec![None],
            file_names: Vec::new(),
            sizes: Vec::new(),
            requests: Vec::new(),
            body_refs: Vec::new(),
            auto_check: false,
            source_attributes: Vec::new(),
        })
        .await
        .expect("batch");
    packages.into_iter().next().expect("package")
}

#[tokio::test]
async fn a_linkgrabber_package_knows_whether_its_priority_was_chosen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("chosen.sqlite"))
        .await
        .expect("database");

    let none = grabber_package(&database, "https://ddownload.com/none", None).await;
    assert_eq!(none.priority, DownloadPriority::Normal);
    assert!(!none.priority_chosen);
    let named = grabber_package(
        &database,
        "https://ddownload.com/named",
        Some(DownloadPriority::Normal),
    )
    .await;
    assert_eq!(named.priority, DownloadPriority::Normal);
    assert!(named.priority_chosen);

    let changed = database
        .update_collector_packages(
            vec![none.id],
            CollectorPackageChange {
                priority: Some(DownloadPriority::Low),
                ..CollectorPackageChange::default()
            },
        )
        .await
        .expect("change");
    assert_eq!(changed[0].priority, DownloadPriority::Low);
    assert!(changed[0].priority_chosen);
}

#[tokio::test]
async fn an_nzb_package_is_chosen_only_when_a_priority_was_named() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("nzb.sqlite"))
        .await
        .expect("database");
    let downloads = directory.path().join("downloads");

    let plain = database
        .add_nzb_import(dropped_nzb(
            "plain",
            &"a1".repeat(32),
            None,
            IngressSource::Manual,
            None,
        ))
        .await
        .expect("import");
    let package = database
        .enqueue_nzb_import(plain.id, downloads.clone(), None, false)
        .await
        .expect("enqueue");
    assert_eq!(package.priority, DownloadPriority::Normal);
    assert!(!package.priority_chosen);

    let named = database
        .add_nzb_import(dropped_nzb(
            "named",
            &"b2".repeat(32),
            None,
            IngressSource::Manual,
            None,
        ))
        .await
        .expect("import");
    let package = database
        .enqueue_nzb_import(named.id, downloads, DownloadPriority::Normal, false)
        .await
        .expect("enqueue");
    assert_eq!(package.priority, DownloadPriority::Normal);
    assert!(package.priority_chosen);
}
