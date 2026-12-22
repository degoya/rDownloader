//! What a package made by the regroup after the online check takes over from the package its links
//! come from (RD-1620-16): the archive password, the unpack level and the script.

use rd_core::{IngressSource, PostprocessLevel};

use super::temp_database;
use crate::{CollectorPackageChange, Database};

const PASSWORD: &str = "handed-over";

async fn open(directory: &std::path::Path) -> Database {
    let database = temp_database(directory).await;
    database
        .install_file_vault(directory.join("secrets"))
        .await
        .expect("vault");
    database
}

/// Links whose addresses name no file, in one auto-named package with a password, a level and a
/// script; then the check reveals `names` and the batch is regrouped.
async fn regrouped(database: &Database, names: &[&str]) -> Vec<rd_core::CollectorPackage> {
    let urls: Vec<url::Url> = (0..names.len())
        .map(|index| {
            format!("https://ddownload.com/aaa{index}11bbb/entry")
                .parse()
                .expect("URL")
        })
        .collect();
    let (batch, packages, candidates) = database
        .add_collector_batch(crate::NewCollectorBatch {
            package_hints: Vec::new(),
            mirror_hints: Vec::new(),
            source: IngressSource::Manual,
            source_label: None,
            package_name: None,
            password: Some(PASSWORD.to_owned()),
            passwords: Vec::new(),
            category_id: None,
            priority: None,
            providers: vec![None; urls.len()],
            urls,
            file_names: Vec::new(),
            sizes: Vec::new(),
            requests: Vec::new(),
            body_refs: Vec::new(),
            auto_check: true,
            source_attributes: Vec::new(),
        })
        .await
        .expect("batch");
    assert_eq!(packages.len(), 1, "nameless links share one package");
    database
        .update_collector_packages(
            vec![packages[0].id],
            CollectorPackageChange {
                postprocess_level: Some(Some(PostprocessLevel::Unpack)),
                script: Some(Some("tidy.sh".to_owned())),
                ..CollectorPackageChange::default()
            },
        )
        .await
        .expect("level and script");
    for (candidate, name) in candidates.iter().zip(names) {
        if name.is_empty() {
            continue;
        }
        database
            .record_candidate_check(
                candidate.id,
                Some(rd_core::LinkCheckResult {
                    url: candidate.url.clone(),
                    status: rd_core::LinkStatus::Online,
                    file_name: Some((*name).to_owned()),
                    size: None,
                    media: None,
                }),
                None,
                false,
                None,
            )
            .await
            .expect("record");
    }
    database
        .regroup_collector_batches(vec![batch.id])
        .await
        .expect("regroup");
    database.list_collector_packages().await.expect("packages")
}

fn assert_inherited(packages: &[rd_core::CollectorPackage]) {
    for package in packages {
        let name = &package.name;
        assert_eq!(package.password.as_deref(), Some(PASSWORD), "{name}");
        assert_eq!(
            package.postprocess_level,
            Some(PostprocessLevel::Unpack),
            "{name}"
        );
        assert_eq!(package.script.as_deref(), Some("tidy.sh"), "{name}");
    }
}

#[tokio::test]
async fn a_renamed_package_keeps_password_level_and_script() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;

    let packages = regrouped(&database, &["Movie.part1.rar", "Movie.part2.rar"]).await;

    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].name, "Movie");
    assert_inherited(&packages);
}

/// Each of them has an entry of its own: removing one leaves the other its password.
#[tokio::test]
async fn every_package_of_a_split_gets_a_password_of_its_own() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;

    let packages = regrouped(
        &database,
        &["Movie.part1.rar", "Series.S01E01.mkv", "Album.zip"],
    )
    .await;

    assert_eq!(packages.len(), 3);
    assert_inherited(&packages);

    database
        .delete_collector_package(packages[0].id)
        .await
        .expect("delete");
    let left = database.list_collector_packages().await.expect("packages");
    assert_eq!(left.len(), 2);
    assert_inherited(&left);
}
