//! What a settings import does with the rows that name a category the bundle does not carry
//! (RD-1650-19): they lose the category, as they do when it is deleted by hand, and the rows that
//! name one the bundle carries keep it.

use rd_core::{Category, CategoryId, CategoryMapping, PackageId, StorageRootConfig, StorageRootId};
use rd_db::{
    ConfigReplacement, Database, NewCategory, NewLinkFilterRule, NewPackage, NewStorageRoot,
    ReplacementStreamChannel, ReplacementSubscription,
};

use crate::fixtures::open;
use crate::settings_import_children::{named_subscription, polled_subscription};

/// Every table with a category column an import has to leave without a missing one.
const TABLES: [&str; 9] = [
    "packages",
    "category_rules",
    "hotfolders",
    "nzb_imports",
    "collector_packages",
    "link_candidates",
    "subscriptions",
    "stream_channels",
    "link_filter_rules",
];

async fn root(database: &Database) -> StorageRootConfig {
    database
        .create_storage_root(
            StorageRootId::new(),
            NewStorageRoot {
                name: "Downloads".to_owned(),
                path: "/downloads".to_owned(),
                is_default: true,
                minimum_free_bytes: None,
            },
        )
        .await
        .expect("storage root")
}

async fn category(database: &Database, name: &str, root: StorageRootId) -> Category {
    database
        .create_category(NewCategory {
            name: name.to_owned(),
            color: "#38BDF8".to_owned(),
            storage_root_id: root,
            relative_path: name.to_lowercase(),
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
        .expect("category")
}

async fn package(database: &Database, name: &str, category: CategoryId) -> PackageId {
    database
        .create_package(NewPackage {
            id: PackageId::new(),
            name: name.to_owned(),
            destination: format!("/downloads/{name}"),
            category_id: Some(category),
            priority: None,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package")
        .id
}

async fn category_of(database: &Database, package: PackageId) -> Option<CategoryId> {
    database
        .get_package(package)
        .await
        .expect("read")
        .expect("the package stays")
        .category_id
}

fn mapping(source: &str, category_id: CategoryId) -> CategoryMapping {
    CategoryMapping {
        source_category: source.to_owned(),
        category_id,
    }
}

fn channel(category_id: CategoryId) -> ReplacementStreamChannel {
    ReplacementStreamChannel {
        id: rd_core::StreamChannelId::new(),
        url: "https://example.test/live".to_owned(),
        name: "Live".to_owned(),
        quality: None,
        category_id: Some(category_id),
        enabled: true,
        recording: rd_core::RecordingPolicy::default(),
    }
}

#[tokio::test]
async fn after_an_import_nothing_names_a_category_that_is_gone() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;
    let root = root(&database).await;
    let kept = category(&database, "Kept", root.id).await;
    let gone = category(&database, "Gone", root.id).await;
    let kept_package = package(&database, "kept", kept.id).await;
    let gone_package = package(&database, "gone", gone.id).await;
    let subscription = polled_subscription(&database, "feed").await;
    for (name, target) in [("to kept", kept.id), ("to gone", gone.id)] {
        database
            .create_link_filter_rule(NewLinkFilterRule {
                name: name.to_owned(),
                enabled: true,
                name_pattern: Some("*.mkv".to_owned()),
                name_syntax: rd_core::LinkFilterNameSyntax::Glob,
                size_min: None,
                size_max: None,
                extensions: Vec::new(),
                hoster: None,
                source: None,
                without_resolver: false,
                action: rd_core::LinkFilterAction::Route,
                package_name: None,
                category_id: Some(target),
            })
            .await
            .expect("link filter rule");
    }

    let dangling = ReplacementSubscription {
        category_id: Some(gone.id),
        category_map: vec![mapping("5030", kept.id), mapping("5040", gone.id)],
        ..named_subscription(&subscription, "feed")
    };
    let (kept_channel, gone_channel) = (channel(kept.id), channel(gone.id));
    let kept_channel_id = kept_channel.id;
    database
        .replace_config(ConfigReplacement {
            storage_roots: vec![root],
            categories: vec![kept.clone()],
            subscriptions: vec![dangling],
            stream_channels: vec![
                kept_channel,
                ReplacementStreamChannel {
                    url: "https://example.test/other".to_owned(),
                    ..gone_channel
                },
            ],
            ..ConfigReplacement::default()
        })
        .await
        .expect("import");

    assert_eq!(category_of(&database, gone_package).await, None);
    assert_eq!(category_of(&database, kept_package).await, Some(kept.id));
    let subscriptions = database.list_subscriptions().await.expect("subscriptions");
    assert_eq!(subscriptions[0].category_id, None);
    assert_eq!(subscriptions[0].category_map, [mapping("5030", kept.id)]);
    for channel in database.list_stream_channels().await.expect("channels") {
        let expected = (channel.id == kept_channel_id).then_some(kept.id);
        assert_eq!(channel.category_id, expected, "{}", channel.url);
    }
    // The columns themselves: some reads already hide a missing category.
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", database.path().display()))
        .await
        .expect("pool");
    for table in TABLES {
        let dangling: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM {table} WHERE category_id IS NOT NULL \
             AND category_id NOT IN (SELECT id FROM categories)"
        )))
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(dangling, 0, "{table}");
    }
    let routed: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM link_filter_rules WHERE category_id IS NOT NULL")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(routed, 1, "the rule for the kept category keeps it");
    pool.close().await;
}

/// A category cannot be without a storage root, so such a bundle replaces nothing at all.
#[tokio::test]
async fn an_import_whose_category_names_a_missing_root_changes_nothing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;
    let root = root(&database).await;
    let movies = category(&database, "Movies", root.id).await;
    let kept = package(&database, "kept", movies.id).await;

    database
        .replace_config(ConfigReplacement {
            storage_roots: vec![root.clone()],
            categories: vec![Category {
                storage_root_id: StorageRootId::new(),
                ..movies.clone()
            }],
            ..ConfigReplacement::default()
        })
        .await
        .expect_err("the category's root is missing");

    let categories = database.list_categories().await.expect("categories");
    assert_eq!(categories.len(), 1);
    assert_eq!(categories[0].storage_root_id, root.id);
    assert_eq!(category_of(&database, kept).await, Some(movies.id));
}
