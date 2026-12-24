//! The bundled sync: what a start installs, updates, leaves alone and removes, and what an
//! updated plugin claims newly.

use super::{BundledPolicy, sync_bundled};
use crate::{PluginInstaller, PluginVerifier, packager::package_plugin};

pub(super) const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
const DEV_PUBLIC_KEY: &str = "5C0fhOCoSaW9Ucdh1x3lUw05IX8YfNzJcgXkgnwjzeY=";

pub(super) fn manifest(version: &str) -> Vec<u8> {
    format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "019d0000-0000-7000-8000-00000000bbbb"
name = "Bundled"
version = "{version}"
key_id = "dev"
public_key = "{DEV_PUBLIC_KEY}"
max_concurrent_downloads = 1

[capabilities.net_http]
domains = ["example.test"]

[metadata]
description = "Bundled fixture"
author = "rDownloader"

[provider]
slug = "bundled"
kind = "hoster"
credentials = "api_key"
"#
    )
    .into_bytes()
}

#[tokio::test]
async fn installs_new_versions_and_skips_equal_or_older_ones() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    std::fs::write(
        bundled.join("bundled-1.0.0.rdplug"),
        package_plugin(&manifest("1.0.0"), EMPTY_COMPONENT, &[], None).expect("package"),
    )
    .expect("write");
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(true));
    let first = sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("sync");
    assert_eq!(first.installed.len(), 1);
    let again = sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("sync again");
    assert_eq!(again.installed.len(), 0);
    assert_eq!(again.skipped, 1);
    std::fs::write(
        bundled.join("bundled-1.1.0.rdplug"),
        package_plugin(&manifest("1.1.0"), EMPTY_COMPONENT, &[], None).expect("package"),
    )
    .expect("write");
    let upgraded = sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("upgrade");
    assert_eq!(upgraded.installed.len(), 1);
    assert_eq!(upgraded.installed[0].1, "1.1.0");
    assert_eq!(installer.list_installed().await.expect("list").len(), 2);
}

/// The same id as [`manifest`], but a different kind of plugin — what an installation that
/// received both halves of the RD-098-03 collision was left holding.
fn foreign_manifest(version: &str) -> Vec<u8> {
    format!(
        r#"manifest_version = 3
plugin_type = "enricher"
api_version = "0.12.0"
id = "019d0000-0000-7000-8000-00000000bbbb"
name = "Squatter"
version = "{version}"
key_id = "dev"
public_key = "{DEV_PUBLIC_KEY}"

[metadata]
description = "Enricher fixture"
author = "rDownloader"

[extension]
slug = "squatter"
claims = ["squatter"]
"#
    )
    .into_bytes()
}

/// A version of another plugin type under a bundled plugin's id is the leftover of an id
/// collision. Left in place it would linger forever and read like a plugin that had been
/// updated, which is exactly how the collision stayed invisible for a release.
#[tokio::test]
async fn a_foreign_plugin_under_a_bundled_id_is_removed_and_reported() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(true));

    // The state the collision left: the foreign package installed under the shared id.
    std::fs::write(
        bundled.join("squatter-0.9.0.rdplug"),
        package_plugin(&foreign_manifest("0.9.0"), EMPTY_COMPONENT, &[], None).expect("package"),
    )
    .expect("write");
    sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("seed");
    std::fs::remove_file(bundled.join("squatter-0.9.0.rdplug")).expect("remove");
    assert_eq!(installer.list_installed().await.expect("list").len(), 1);

    // Now the release ships only the plugin that owns the id.
    std::fs::write(
        bundled.join("bundled-1.0.0.rdplug"),
        package_plugin(&manifest("1.0.0"), EMPTY_COMPONENT, &[], None).expect("package"),
    )
    .expect("write");
    let report = sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("sync");

    assert_eq!(report.installed.len(), 1);
    assert_eq!(
        report.orphaned.len(),
        1,
        "the leftover is reported, not silently kept"
    );
    assert_eq!(report.orphaned[0].1, "0.9.0");
    assert_eq!(report.orphaned[0].2, "enricher");
    let installed = installer.list_installed().await.expect("list");
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].plugin_type.as_str(), "resolver");
}

/// The bundled plugin's own older versions share its type and must survive: the cleanup is
/// about foreign packages, not about pruning version history.
#[tokio::test]
async fn older_versions_of_the_same_plugin_are_left_alone() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(true));
    for version in ["1.0.0", "1.1.0"] {
        std::fs::write(
            bundled.join(format!("bundled-{version}.rdplug")),
            package_plugin(&manifest(version), EMPTY_COMPONENT, &[], None).expect("package"),
        )
        .expect("write");
        sync_bundled(&installer, &bundled, BundledPolicy::All)
            .await
            .expect("sync");
    }
    let report = sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("sync");
    assert!(report.orphaned.is_empty());
    assert_eq!(installer.list_installed().await.expect("list").len(), 2);
}

#[tokio::test]
async fn unsigned_bundles_are_rejected_outside_development_mode() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    std::fs::write(
        bundled.join("x.rdplug"),
        package_plugin(&manifest("1.0.0"), EMPTY_COMPONENT, &[], None).expect("package"),
    )
    .expect("write");
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(false));
    let report = sync_bundled(&installer, &bundled, BundledPolicy::All)
        .await
        .expect("sync");
    assert!(report.installed.is_empty());
    assert_eq!(report.rejected.len(), 1);
}

/// A post-processing step: a service that needs no account, which a first start installs.
fn account_free_manifest() -> Vec<u8> {
    format!(
        r#"manifest_version = 3
plugin_type = "postprocess"
api_version = "0.12.0"
id = "019d0000-0000-7000-8000-00000000cccc"
name = "Checksums"
version = "1.0.0"
key_id = "dev"
public_key = "{DEV_PUBLIC_KEY}"

[metadata]
description = "Post-processing fixture"
author = "rDownloader"

[extension]
slug = "checksums"
claims = []
"#
    )
    .into_bytes()
}

fn write_package(directory: &std::path::Path, name: &str, manifest: &[u8]) {
    std::fs::write(
        directory.join(name),
        package_plugin(manifest, EMPTY_COMPONENT, &[], None).expect("package"),
    )
    .expect("write");
}

/// RD-160-05: an update run keeps what is installed current and installs nothing new. A
/// plugin that is not installed — never chosen, removed, or new in this release — is
/// offered as available instead.
#[tokio::test]
async fn installed_only_updates_what_is_installed_and_offers_the_rest() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    write_package(&bundled, "bundled-1.0.0.rdplug", &manifest("1.0.0"));
    write_package(&bundled, "checksums-1.0.0.rdplug", &account_free_manifest());
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(true));

    let report = sync_bundled(&installer, &bundled, BundledPolicy::InstalledOnly)
        .await
        .expect("sync");
    assert!(report.installed.is_empty());
    assert_eq!(report.available, 2);
    assert!(installer.list_installed().await.expect("list").is_empty());
    let services = installer.bundled_services();
    let keys: Vec<&str> = services
        .iter()
        .map(|service| service.key.as_str())
        .collect();
    assert_eq!(keys, ["bundled", "checksums"], "both are offered");

    // The person installs one of them; the next release ships a newer version of it and a
    // newer version of nothing else.
    installer
        .install(bundled.join("bundled-1.0.0.rdplug"))
        .await
        .expect("install");
    write_package(&bundled, "bundled-1.1.0.rdplug", &manifest("1.1.0"));
    let update = sync_bundled(&installer, &bundled, BundledPolicy::InstalledOnly)
        .await
        .expect("update");
    assert_eq!(update.installed.len(), 1);
    assert_eq!(update.installed[0].1, "1.1.0");
    assert_eq!(update.available, 1, "the unchosen one stays available");
    let installed = installer.list_installed().await.expect("list");
    assert!(installed.iter().all(|manifest| manifest.name == "Bundled"));
}

/// RD-160-05: a fresh installation starts with the services that need no account, so it
/// works before anybody opened the wizard; the ones that need an account wait to be chosen.
#[tokio::test]
async fn a_first_start_installs_only_what_needs_no_account() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    write_package(&bundled, "bundled-1.0.0.rdplug", &manifest("1.0.0"));
    write_package(&bundled, "checksums-1.0.0.rdplug", &account_free_manifest());
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(true));

    let report = sync_bundled(&installer, &bundled, BundledPolicy::FirstStart)
        .await
        .expect("sync");
    assert_eq!(report.installed.len(), 1);
    assert_eq!(report.available, 1);
    let installed = installer.list_installed().await.expect("list");
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].name, "Checksums");
}

/// RD-1650-29: a bundled update does not wait, and the report names what it claims newly; one that
/// claims no more, or a plugin installed for the first time, names nothing.
#[tokio::test]
async fn an_update_from_the_bundle_that_claims_more_names_what_is_new() {
    let directory = tempfile::tempdir().expect("tempdir");
    let bundled = directory.path().join("bundled");
    std::fs::create_dir_all(&bundled).expect("bundled dir");
    let installer =
        PluginInstaller::new(directory.path().join("plugins"), PluginVerifier::new(true));
    let mut widened = Vec::new();
    for (version, domains) in [
        ("1.0.0", r#"["example.test"]"#),
        ("1.1.0", r#"["example.test"]"#),
        ("1.2.0", r#"["example.test", "new.example.test"]"#),
    ] {
        let manifest = String::from_utf8(manifest(version))
            .expect("utf-8")
            .replace(r#"["example.test"]"#, domains);
        std::fs::write(
            bundled.join(format!("bundled-{version}.rdplug")),
            package_plugin(manifest.as_bytes(), EMPTY_COMPONENT, &[], None).expect("package"),
        )
        .expect("write");
        let report = sync_bundled(&installer, &bundled, BundledPolicy::All)
            .await
            .expect("sync");
        assert_eq!(
            report.installed.len(),
            1,
            "{version}: {:?}",
            report.rejected
        );
        widened.extend(report.widened);
    }
    assert_eq!(widened.len(), 1, "{widened:?}");
    assert_eq!(widened[0].from, "1.1.0");
    assert_eq!(widened[0].version, "1.2.0");
    assert_eq!(widened[0].added.links, ["new.example.test"]);
    assert_eq!(
        widened[0].added.permissions.http_domains,
        ["new.example.test"]
    );
}
