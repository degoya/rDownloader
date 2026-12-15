//! A category's default priority, stored and read back (RD-1590-04).

use rd_core::{CategoryId, DownloadPriority, PackageId, StorageRootId};

use crate::{Database, NewCategory, NewPackage, NewStorageRoot};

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

fn package(category_id: Option<CategoryId>, priority: DownloadPriority) -> NewPackage {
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

/// A package without a priority of its own (`normal`) takes its category's; one with its own,
/// or without a category, keeps what it brought; a category without one changes nothing.
#[tokio::test]
async fn a_new_package_inherits_its_category_priority() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("inherit.sqlite3"))
        .await
        .expect("database");
    let (id, _) = category(&database, directory.path()).await;

    let plain = database
        .create_package(package(Some(id), DownloadPriority::Normal))
        .await
        .expect("package");
    assert_eq!(plain.priority, DownloadPriority::Normal);

    assert!(
        database
            .set_category_default_priority(id, Some(DownloadPriority::High))
            .await
            .expect("set")
    );
    let inherited = database
        .create_package(package(Some(id), DownloadPriority::Normal))
        .await
        .expect("package");
    assert_eq!(inherited.priority, DownloadPriority::High);
    let stored = database
        .get_package(inherited.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!(stored.priority, DownloadPriority::High);

    let own = database
        .create_package(package(Some(id), DownloadPriority::Low))
        .await
        .expect("package");
    assert_eq!(own.priority, DownloadPriority::Low);
    let without = database
        .create_package(package(None, DownloadPriority::Normal))
        .await
        .expect("package");
    assert_eq!(without.priority, DownloadPriority::Normal);
}
