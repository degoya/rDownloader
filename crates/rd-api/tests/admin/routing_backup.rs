use crate::common;

use axum::{Router, http::StatusCode};
use common::{Harness, test_harness};

async fn seed_routing(harness: &Harness, directory: &std::path::Path) -> rd_core::CategoryId {
    let root = harness
        .database
        .create_storage_root(
            rd_core::StorageRootId::new(),
            rd_db::NewStorageRoot {
                name: "Primary".to_owned(),
                path: directory.join("downloads").to_string_lossy().into_owned(),
                is_default: true,
                minimum_free_bytes: None,
            },
        )
        .await
        .expect("storage root");
    let category = harness
        .database
        .create_category(rd_db::NewCategory {
            name: "Movies".to_owned(),
            color: "#336699".to_owned(),
            storage_root_id: root.id,
            relative_path: "movies".to_owned(),
            is_default: true,
            selectable: true,
            postprocess_level: Some(rd_core::PostprocessLevel::Unpack),
            script: None,
            cleanup_extensions: Some(vec!["nfo".to_owned()]),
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
    harness
        .database
        .create_category_rule(rd_db::NewCategoryRule {
            name: "Movie files".to_owned(),
            priority: 10,
            source: Some(rd_core::IngressSource::Manual),
            domain: None,
            protocol: None,
            extension: Some("mkv".to_owned()),
            mime_type: None,
            name_regex: None,
            name_target: rd_core::CategoryRuleNameTarget::Package,
            category_id: category.id,
            enabled: true,
        })
        .await
        .expect("rule");
    category.id
}

async fn export(router: &Router) -> serde_json::Value {
    let (status, bundle) = common::get_json(router, "/api/v1/routing/export").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        bundle.is_object(),
        "the export is a JSON document: {bundle}"
    );
    bundle
}

async fn import(router: &Router, bundle: serde_json::Value) -> (StatusCode, serde_json::Value) {
    common::post_json_strict(router, "/api/v1/routing/import", bundle).await
}

#[tokio::test]
async fn export_resolves_names_and_reimport_is_idempotent() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let bundle = export(&harness.router).await;
    assert_eq!(bundle["format"], "rdownloader-routing-bundle");
    assert_eq!(bundle["categories"][0]["storage_root_name"], "Primary");
    assert_eq!(bundle["rules"][0]["category_name"], "Movies");

    let (status, summary) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["categories_created"], 0);
    assert_eq!(summary["categories_skipped"], 1);
    assert_eq!(summary["rules_created"], 0);
    assert_eq!(summary["rules_skipped"], 1);
    assert_eq!(
        harness
            .database
            .list_categories()
            .await
            .expect("categories")
            .len(),
        1
    );
}

/// Each part exports on its own; without `part` the export carries both, as it always did.
#[tokio::test]
async fn categories_and_rules_export_on_their_own() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;

    let (status, categories) =
        common::get_json(&harness.router, "/api/v1/routing/export?part=categories").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(categories["categories"][0]["name"], "Movies");
    assert_eq!(categories["rules"], serde_json::json!([]));

    let (status, rules) =
        common::get_json(&harness.router, "/api/v1/routing/export?part=rules").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rules["categories"], serde_json::json!([]));
    assert_eq!(rules["rules"][0]["category_name"], "Movies");

    let both = export(&harness.router).await;
    assert_eq!(both["categories"].as_array().map(Vec::len), Some(1));
    assert_eq!(both["rules"].as_array().map(Vec::len), Some(1));

    // A rules-only file imports against categories that exist by name on the target.
    let (status, summary) = import(&harness.router, rules).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["categories_created"], 0);
    assert_eq!(
        summary["rules_skipped"], 1,
        "the same rule is already there"
    );

    let (status, _) =
        common::get_json(&harness.router, "/api/v1/routing/export?part=everything").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn import_merges_new_entries_and_keeps_existing_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let mut bundle = export(&harness.router).await;
    bundle["categories"]
        .as_array_mut()
        .expect("categories")
        .push(serde_json::json!({
            "name": "Series",
            "color": "#00AA00",
            "storage_root_name": "Primary",
            "relative_path": "series",
            "is_default": true
        }));
    bundle["rules"]
        .as_array_mut()
        .expect("rules")
        .push(serde_json::json!({
            "name": "Series rule",
            "priority": 20,
            "extension": "mp4",
            "category_name": "Series",
            "enabled": true
        }));

    let (status, summary) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["categories_created"], 1);
    assert_eq!(summary["categories_skipped"], 1);
    assert_eq!(summary["rules_created"], 1);
    assert_eq!(summary["rules_skipped"], 1);

    let categories = harness
        .database
        .list_categories()
        .await
        .expect("categories");
    let series = categories
        .iter()
        .find(|category| category.name == "Series")
        .expect("imported category");
    // The target already has a default category; the bundle must not displace it.
    assert!(!series.is_default);
    assert!(
        categories
            .iter()
            .find(|category| category.name == "Movies")
            .expect("existing category")
            .is_default
    );
    let rules = harness.database.list_category_rules().await.expect("rules");
    let series_rule = rules
        .iter()
        .find(|rule| rule.name == "Series rule")
        .expect("imported rule");
    assert_eq!(series_rule.category_id, series.id);
    // A bundle written before RD-1140-02 has no `name_target`: the rule targets the file name.
    assert_eq!(
        series_rule.name_target,
        rd_core::CategoryRuleNameTarget::File
    );
}

/// RD-1140-02: the name target travels with the rule, out and back in.
#[tokio::test]
async fn the_name_target_survives_export_and_import() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let mut bundle = export(&harness.router).await;
    assert_eq!(bundle["rules"][0]["name_target"], "package");
    bundle["rules"][0]["name"] = serde_json::json!("Movie packages");

    let (status, summary) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["rules_created"], 1);
    let imported = harness
        .database
        .list_category_rules()
        .await
        .expect("rules")
        .into_iter()
        .find(|rule| rule.name == "Movie packages")
        .expect("imported rule");
    assert_eq!(
        imported.name_target,
        rd_core::CategoryRuleNameTarget::Package
    );
}

#[tokio::test]
async fn missing_storage_root_skips_category_and_dependent_rule() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let bundle = serde_json::json!({
        "format": "rdownloader-routing-bundle",
        "version": 1,
        "exported_at": "2026-01-01T00:00:00Z",
        "app_version": "0.0.0",
        "categories": [{
            "name": "Orphan",
            "color": "#112233",
            "storage_root_name": "Nope",
            "relative_path": "orphan",
            "is_default": false
        }],
        "rules": [{
            "name": "Orphan rule",
            "priority": 1,
            "category_name": "Orphan",
            "enabled": true
        }]
    });
    let (status, summary) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["categories_created"], 0);
    assert_eq!(summary["categories_skipped"], 1);
    assert_eq!(summary["rules_created"], 0);
    assert_eq!(summary["rules_skipped"], 1);
}

#[tokio::test]
async fn invalid_format_and_version_are_rejected() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let base = serde_json::json!({
        "format": "rdownloader-routing-bundle",
        "version": 1,
        "exported_at": "2026-01-01T00:00:00Z",
        "app_version": "0.0.0",
        "categories": [],
        "rules": []
    });
    let mut wrong_format = base.clone();
    wrong_format["format"] = serde_json::json!("something-else");
    let (status, error) = import(&harness.router, wrong_format).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["code"], "routing.backup_invalid");

    let mut wrong_version = base;
    wrong_version["version"] = serde_json::json!(999);
    let (status, error) = import(&harness.router, wrong_version).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["code"], "routing.backup_version_unsupported");
}

/// A bundle naming the same rule twice creates it once (audit 1.9.1, API-12): the names the
/// import has just created count as existing for the entries after them.
#[tokio::test]
async fn a_rule_named_twice_in_one_bundle_is_created_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let rule = serde_json::json!({
        "name": "Video files",
        "priority": 5,
        "extension": "avi",
        "category_name": "Movies",
        "enabled": true
    });
    let bundle = serde_json::json!({
        "format": "rdownloader-routing-bundle",
        "version": 1,
        "exported_at": "2026-01-01T00:00:00Z",
        "app_version": "0.0.0",
        "categories": [],
        "rules": [rule.clone(), rule]
    });
    let (status, summary) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["rules_created"], 1);
    assert_eq!(summary["rules_skipped"], 1);
    let named = harness
        .database
        .list_category_rules()
        .await
        .expect("rules")
        .into_iter()
        .filter(|rule| rule.name == "Video files")
        .count();
    assert_eq!(named, 1);
}

/// RD-1500-03: a rule whose `name_regex` compiles past 1 MiB (`\w{100}`, some 5 MB, within the
/// `regex` crate's 10 MiB default) is not imported but counted as skipped; `(?i)\.nfo$` is.
#[tokio::test]
async fn a_rule_with_a_name_regex_past_one_mebibyte_is_skipped() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let rule = |name: &str, name_regex: &str| {
        serde_json::json!({
            "name": name, "priority": 5, "name_regex": name_regex,
            "category_name": "Movies", "enabled": true
        })
    };
    let bundle = serde_json::json!({
        "format": "rdownloader-routing-bundle",
        "version": 1,
        "exported_at": "2026-01-01T00:00:00Z",
        "app_version": "0.0.0",
        "rules": [rule("Large", r"\w{100}"), rule("Info files", r"(?i)\.nfo$")]
    });
    let (status, summary) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["rules_created"], 1, "{summary}");
    assert_eq!(summary["rules_skipped"], 1, "{summary}");
    let names: Vec<_> = harness
        .database
        .list_category_rules()
        .await
        .expect("rules")
        .into_iter()
        .map(|rule| rule.name)
        .collect();
    assert!(names.contains(&"Info files".to_owned()), "{names:?}");
    assert!(!names.contains(&"Large".to_owned()), "{names:?}");
}

/// A section longer than the bundle cap is refused before anything is written (API-12).
#[tokio::test]
async fn an_oversized_bundle_is_refused_before_any_write() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_routing(&harness, directory.path()).await;
    let max = rd_api_core::error_codes::MAX_BUNDLE_SECTION_ENTRIES;
    let rules: Vec<serde_json::Value> = (0..=max)
        .map(|index| {
            serde_json::json!({
                "name": format!("Rule {index}"),
                "priority": 1,
                "extension": "avi",
                "category_name": "Movies",
                "enabled": true
            })
        })
        .collect();
    let bundle = serde_json::json!({
        "format": "rdownloader-routing-bundle",
        "version": 1,
        "exported_at": "2026-01-01T00:00:00Z",
        "app_version": "0.0.0",
        "categories": [{
            "name": "Series",
            "color": "#00AA00",
            "storage_root_name": "Primary",
            "relative_path": "series",
            "is_default": false
        }],
        "rules": rules
    });
    let (status, error) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["code"], "request.bulk_range");
    assert_eq!(error["params"]["max"], max.to_string());
    assert_eq!(
        harness
            .database
            .list_categories()
            .await
            .expect("categories")
            .len(),
        1,
        "the category ahead of the oversized rules was not created"
    );
}

/// `selectable` (RD-1260-03): stored and read back, absent meaning offered, carried by the
/// bundle — and refused for the default category, named default or default already.
#[tokio::test]
async fn a_category_hidden_from_the_pickers_round_trips_and_the_default_refuses_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let default_id = seed_routing(&harness, directory.path()).await;
    let (_, categories) = common::get_json(&harness.router, "/api/v1/categories").await;
    assert_eq!(categories[0]["selectable"], true, "{categories}");
    let root_id = categories[0]["storage_root_id"]
        .as_str()
        .expect("root id")
        .to_owned();
    let body = |name: &str, is_default: bool, selectable: bool| {
        serde_json::json!({
            "name": name,
            "color": "#336699",
            "storage_root_id": root_id,
            "relative_path": name.to_lowercase(),
            "is_default": is_default,
            "selectable": selectable,
        })
    };

    let (status, hidden) = common::post_json(
        &harness.router,
        "/api/v1/categories",
        body("Automation", false, false),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{hidden}");
    assert_eq!(hidden["selectable"], false);
    let hidden_id = hidden["id"].as_str().expect("id").to_owned();
    let (_, categories) = common::get_json(&harness.router, "/api/v1/categories").await;
    let stored = categories
        .as_array()
        .expect("categories")
        .iter()
        .find(|category| category["id"] == hidden_id.as_str())
        .expect("the hidden category is listed");
    assert_eq!(stored["selectable"], false, "{stored}");

    let mut plain = body("Plain", false, true);
    plain.as_object_mut().expect("body").remove("selectable");
    let (status, plain) = common::post_json(&harness.router, "/api/v1/categories", plain).await;
    assert_eq!(status, StatusCode::CREATED, "{plain}");
    assert_eq!(plain["selectable"], true, "absent is offered");

    for (uri, request) in [
        ("/api/v1/categories".to_owned(), body("Other", true, false)),
        (
            format!("/api/v1/categories/{default_id}"),
            body("Movies", false, false),
        ),
        (
            format!("/api/v1/categories/{hidden_id}"),
            body("Automation", true, false),
        ),
    ] {
        let (status, refused) = if uri.ends_with("categories") {
            common::post_json(&harness.router, &uri, request).await
        } else {
            common::put_json(&harness.router, &uri, request).await
        };
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {refused}");
        assert_eq!(
            refused["code"], "category.default_not_selectable",
            "{refused}"
        );
    }

    let bundle = export(&harness.router).await;
    let exported = bundle["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .find(|category| category["name"] == "Automation")
        .expect("the hidden category is exported");
    assert_eq!(exported["selectable"], false, "{exported}");
}
