//! A category's default priority, stored and read back (RD-1590-04), and what a package
//! inherits from it unless its priority was chosen (RD-1590-06).

use std::collections::HashMap;

use rd_core::{CategoryId, DownloadPackage, DownloadPriority, PackageId, StorageRootId};

use crate::{CategoryAssignment, Database, NewCategory, NewPackage, NewStorageRoot, PackageChange};

async fn category(database: &Database, directory: &std::path::Path) -> (CategoryId, NewCategory) {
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
    let input = NewCategory {
        name: "Series".to_owned(),
        color: "#38BDF8".to_owned(),
        storage_root_id: root,
        relative_path: "series".to_owned(),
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
    };
    let id = database
        .create_category(input.clone())
        .await
        .expect("category")
        .id;
    (id, input)
}

/// A second category beside [`category`]'s, on the same storage root.
async fn second_category(database: &Database, input: &NewCategory) -> CategoryId {
    database
        .create_category(NewCategory {
            name: "Movies".to_owned(),
            relative_path: "movies".to_owned(),
            is_default: false,
            ..input.clone()
        })
        .await
        .expect("second category")
        .id
}

fn package(category_id: Option<CategoryId>, priority: Option<DownloadPriority>) -> NewPackage {
    NewPackage {
        id: PackageId::new(),
        name: "Episode".to_owned(),
        destination: "/downloads/series/Episode".to_owned(),
        category_id,
        priority,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    }
}

/// A new category has none (`NULL` after migration 0154); set, it survives a reopen and the
/// category editor's own save, and `None` removes it again.
#[tokio::test]
async fn a_default_priority_is_kept_by_an_edit_and_a_reopen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("priority.sqlite3");
    let database = Database::open(&path).await.expect("database");
    let (id, input) = category(&database, directory.path()).await;
    let category = database
        .list_categories()
        .await
        .expect("list")
        .into_iter()
        .find(|category| category.id == id)
        .expect("listed");
    assert_eq!(category.default_priority, None);
    assert_eq!(
        database.list_categories().await.expect("list")[0].default_priority,
        None
    );

    assert!(
        database
            .set_category_default_priority(category.id, Some(DownloadPriority::High))
            .await
            .expect("set")
    );
    database
        .update_category(category.id, input)
        .await
        .expect("edit");
    database.close().await.expect("close");

    let database = Database::open(&path).await.expect("reopen");
    let listed = database.list_categories().await.expect("list");
    assert_eq!(listed[0].default_priority, Some(DownloadPriority::High));

    assert!(
        database
            .set_category_default_priority(category.id, None)
            .await
            .expect("clear")
    );
    assert_eq!(
        database.list_categories().await.expect("list")[0].default_priority,
        None
    );
    assert!(
        !database
            .set_category_default_priority(rd_core::CategoryId::new(), Some(DownloadPriority::Low))
            .await
            .expect("missing")
    );
}

/// A package without a chosen priority takes its category's; one with a chosen priority, or
/// without a category, keeps what it brought; a category without one changes nothing.
#[tokio::test]
async fn a_new_package_inherits_its_category_priority() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("inherit.sqlite3"))
        .await
        .expect("database");
    let (id, _) = category(&database, directory.path()).await;

    let plain = database
        .create_package(package(Some(id), None))
        .await
        .expect("package");
    assert_eq!(plain.priority, DownloadPriority::Normal);
    assert!(!plain.priority_chosen);

    assert!(
        database
            .set_category_default_priority(id, Some(DownloadPriority::High))
            .await
            .expect("set")
    );
    let inherited = database
        .create_package(package(Some(id), None))
        .await
        .expect("package");
    assert_eq!(inherited.priority, DownloadPriority::High);
    assert!(!inherited.priority_chosen);
    let stored = database
        .get_package(inherited.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!(stored.priority, DownloadPriority::High);
    assert!(!stored.priority_chosen);

    let own = database
        .create_package(package(Some(id), Some(DownloadPriority::Low)))
        .await
        .expect("package");
    assert_eq!(own.priority, DownloadPriority::Low);
    assert!(own.priority_chosen);
    let without = database
        .create_package(package(None, None))
        .await
        .expect("package");
    assert_eq!(without.priority, DownloadPriority::Normal);
    assert!(!without.priority_chosen);
}

/// The limitation RD-1590-04 left: `normal` chosen in a category whose default is `high` stays
/// `normal`, read back as chosen (RD-1590-06).
#[tokio::test]
async fn a_chosen_normal_stays_normal_in_a_high_category() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("chosen.sqlite3"))
        .await
        .expect("database");
    let (id, _) = category(&database, directory.path()).await;
    database
        .set_category_default_priority(id, Some(DownloadPriority::High))
        .await
        .expect("set");

    let chosen = database
        .create_package(package(Some(id), Some(DownloadPriority::Normal)))
        .await
        .expect("package");
    assert_eq!(chosen.priority, DownloadPriority::Normal);
    assert!(chosen.priority_chosen);
    let stored = database
        .get_package(chosen.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!(stored.priority, DownloadPriority::Normal);
    assert!(stored.priority_chosen);
}

/// Moves `package` into `category` the way the category change of the queue does.
async fn move_to(
    database: &Database,
    package: PackageId,
    category: Option<CategoryId>,
) -> DownloadPackage {
    let changed = database
        .update_packages(
            vec![package],
            PackageChange {
                category: Some(CategoryAssignment {
                    category_id: category,
                    destinations: HashMap::from([(package, "/downloads/moved/Episode".to_owned())]),
                }),
                priority: None,
                name: None,
                password: None,
                postprocess_level: None,
                script: None,
            },
        )
        .await
        .expect("move");
    changed.into_iter().next().expect("moved package")
}

/// Owner, 2026-12-18: an inherited priority follows the package into another category, back to
/// `normal` without one; a chosen one stays; setting one on the package makes it chosen.
#[tokio::test]
async fn an_inherited_priority_follows_a_category_change_and_a_chosen_one_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("follow.sqlite3"))
        .await
        .expect("database");
    let (series, input) = category(&database, directory.path()).await;
    let movies = second_category(&database, &input).await;
    database
        .set_category_default_priority(series, Some(DownloadPriority::High))
        .await
        .expect("series default");
    database
        .set_category_default_priority(movies, Some(DownloadPriority::Low))
        .await
        .expect("movies default");

    let inherited = database
        .create_package(package(Some(series), None))
        .await
        .expect("inherited");
    let chosen = database
        .create_package(package(Some(series), Some(DownloadPriority::Normal)))
        .await
        .expect("chosen");

    let moved = move_to(&database, inherited.id, Some(movies)).await;
    assert_eq!(moved.priority, DownloadPriority::Low);
    assert!(!moved.priority_chosen);
    let moved = move_to(&database, inherited.id, None).await;
    assert_eq!(moved.priority, DownloadPriority::Normal);
    assert!(!moved.priority_chosen);

    let kept = move_to(&database, chosen.id, Some(movies)).await;
    assert_eq!(kept.priority, DownloadPriority::Normal);
    assert!(kept.priority_chosen);

    let set = database
        .update_packages(
            vec![inherited.id],
            PackageChange {
                category: None,
                priority: Some(DownloadPriority::High),
                name: None,
                password: None,
                postprocess_level: None,
                script: None,
            },
        )
        .await
        .expect("set");
    assert!(set[0].priority_chosen);
    let stays = move_to(&database, inherited.id, Some(movies)).await;
    assert_eq!(stays.priority, DownloadPriority::High);
    assert!(stays.priority_chosen);
}
