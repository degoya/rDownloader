//! A package written for a newer rDownloader (RD-1630-08): what this version does with a
//! `transfer_auth` value it does not know. It must never load such a plugin and send its
//! transfers without the credential they need, nor guess at how the credential travels.

use super::*;

const ID: &str = "019d0000-0000-7000-8000-00000000abcd";

/// The fixture's manifest with a `transfer_auth` of a later version.
fn newer_manifest() -> String {
    format!(
        "{}transfer_auth = \"of_a_later_version\"\n",
        fixture_manifest(&public_key_base64(&plugin_key()))
    )
}

/// The parse fails on the value itself, before any other check: `min_app_version` is read only
/// after it, so the value alone has to keep the package out.
#[test]
fn an_unknown_transfer_auth_ends_the_parse() {
    let error = toml::from_str::<crate::PluginManifest>(&newer_manifest())
        .expect_err("an unknown value")
        .to_string();
    assert!(error.contains("of_a_later_version"), "{error}");
}

/// Nor can it be packaged, which every install path (upload, repository, bundle) reads back.
#[test]
fn a_package_with_an_unknown_transfer_auth_is_not_built() {
    let error = package_plugin(
        newer_manifest().as_bytes(),
        EMPTY_COMPONENT,
        &[],
        Some(&plugin_key()),
    )
    .expect_err("an unknown value");
    assert!(
        format!("{error:#}").contains("parse plugin manifest"),
        "{error:#}"
    );
}

/// Left installed by a newer version (a downgrade): not loaded, and listed as refused under its
/// own name, so a person can see and remove it.
#[tokio::test]
async fn an_installed_package_with_an_unknown_transfer_auth_is_listed_as_refused() {
    let fixture = Fixture::new().await;
    let directory = fixture.installer.root().join(ID).join("1.2.3");
    std::fs::create_dir_all(&directory).expect("version dir");
    std::fs::write(directory.join("manifest.toml"), newer_manifest()).expect("manifest");
    std::fs::write(directory.join("component.wasm"), EMPTY_COMPONENT).expect("component");

    assert!(
        fixture
            .installer
            .list_installed()
            .await
            .expect("installed")
            .is_empty()
    );
    let refused = fixture
        .installer
        .list_incompatible()
        .await
        .expect("incompatible");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].name, "Fixture");
    assert_eq!(refused[0].version, "1.2.3");
    assert_eq!(refused[0].code, "plugin.manifest_outdated");
}

/// The index says it before anything is downloaded: a `min_app_version` above the running
/// version makes the offer `AppTooOld`, and it is never the newest one this version runs.
#[test]
fn an_offer_for_a_newer_version_is_not_chosen() {
    let mut entry =
        describe_package(&package("1.2.4"), file_name("1.2.4"), None).expect("describe");
    entry.min_app_version = Some("1.63.0".to_owned());
    let contracts = [entry.api_version.as_str()];
    assert_eq!(
        compatibility_with(&entry, &contracts, "1.62.0"),
        PackageCompatibility::AppTooOld
    );
    assert_eq!(
        compatibility_with(&entry, &contracts, "1.63.0"),
        PackageCompatibility::Compatible
    );
    let offers = vec![Offer {
        repository_id: OFFICIAL_REPOSITORY_ID.to_owned(),
        repository_name: "Official".to_owned(),
        official: true,
        compatibility: PackageCompatibility::AppTooOld,
        entry,
        installed_version: None,
    }];
    assert!(newest_compatible(&offers).is_empty());
}
