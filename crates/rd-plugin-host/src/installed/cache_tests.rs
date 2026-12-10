//! The kept verified contents (RD-1560-21): answered without reading a component while nothing
//! changed, and read again after every change that decides what they hold.

use ed25519_dalek::SigningKey;

use crate::{
    PluginInstaller, PluginType,
    installed::tests::{EMPTY_COMPONENT, installer_with, signed_archive_named},
    package_digest,
};

/// Installs `Fixture` at `version`; returns the plugin id and the signed manifest bytes.
async fn install(
    installer: &PluginInstaller,
    signing: &SigningKey,
    version: &str,
) -> (String, Vec<u8>) {
    let (archive, manifest) = signed_archive_named(signing, "Fixture", version, &[]);
    let installed = installer.install_bytes(archive).await.expect("install");
    (installed.manifest.id.to_string(), manifest)
}

/// The versions the next provider listing answers with, in its order.
async fn listed(installer: &PluginInstaller) -> Vec<String> {
    installer
        .verified_manifests()
        .await
        .expect("the verified manifests")
        .into_iter()
        .map(|manifest| manifest.version)
        .collect()
}

#[tokio::test]
async fn a_second_listing_reads_no_component() {
    let directory = tempfile::tempdir().expect("tempdir");
    let signing = SigningKey::from_bytes(&[41_u8; 32]);
    let installer = installer_with(&signing, directory.path());
    install(&installer, &signing, "1.0.0").await;
    install(&installer, &signing, "2.0.0").await;

    assert_eq!(listed(&installer).await, ["2.0.0", "1.0.0"]);
    assert_eq!(installer.verified_component_reads(), 2);

    // The API holds a clone; it shares the kept answer, and the locale bundle reads it too.
    let clone = installer.clone();
    assert_eq!(listed(&clone).await, ["2.0.0", "1.0.0"]);
    let bundle = clone.locale_bundle("en".to_owned()).await.expect("bundle");
    assert_eq!(bundle["providers"]["fixture"]["name"], "Fixture");
    assert_eq!(
        installer.verified_component_reads(),
        2,
        "nothing changed, so no request after the first may read a component"
    );
}

#[tokio::test]
async fn a_revocation_reaches_the_very_next_request() {
    let directory = tempfile::tempdir().expect("tempdir");
    let signing = SigningKey::from_bytes(&[43_u8; 32]);
    let installer = installer_with(&signing, directory.path());
    install(&installer, &signing, "1.0.0").await;
    let (_, withdrawn) = install(&installer, &signing, "2.0.0").await;
    assert_eq!(listed(&installer).await, ["2.0.0", "1.0.0"]);

    // Through a clone's verifier, as the trust routes reach it.
    installer
        .clone()
        .verifier()
        .revoke_package_digest(package_digest(&withdrawn, EMPTY_COMPONENT, &[]))
        .expect("withdraw the digest");
    assert_eq!(
        listed(&installer).await,
        ["1.0.0"],
        "a withdrawn version must not be answered from before its withdrawal"
    );

    assert!(
        installer
            .verifier()
            .revoke_key("fixture-v1")
            .expect("revoke the key")
    );
    assert!(listed(&installer).await.is_empty());
    let bundle = installer
        .locale_bundle("en".to_owned())
        .await
        .expect("bundle");
    assert!(
        bundle["providers"].get("fixture").is_none(),
        "a revoked key's plugin must leave the interface bundle at once"
    );
}

#[tokio::test]
async fn installing_and_removing_change_the_list_without_a_restart() {
    let directory = tempfile::tempdir().expect("tempdir");
    let signing = SigningKey::from_bytes(&[47_u8; 32]);
    let installer = installer_with(&signing, directory.path());
    assert!(listed(&installer).await.is_empty());

    let (id, _) = install(&installer, &signing, "1.0.0").await;
    assert_eq!(listed(&installer).await, ["1.0.0"]);
    install(&installer, &signing, "2.0.0").await;
    assert_eq!(listed(&installer).await, ["2.0.0", "1.0.0"]);

    assert!(
        installer
            .remove_version(&id, "2.0.0")
            .await
            .expect("remove")
    );
    assert_eq!(listed(&installer).await, ["1.0.0"]);
    assert!(
        installer
            .remove_version(&id, "1.0.0")
            .await
            .expect("remove")
    );
    assert!(listed(&installer).await.is_empty());
}

#[tokio::test]
async fn a_switch_applies_to_the_next_answer() {
    let directory = tempfile::tempdir().expect("tempdir");
    let signing = SigningKey::from_bytes(&[53_u8; 32]);
    let installer = installer_with(&signing, directory.path());
    let (id, _) = install(&installer, &signing, "1.0.0").await;
    assert_eq!(listed(&installer).await, ["1.0.0"]);

    installer.set_disabled([id]);
    assert!(listed(&installer).await.is_empty());
    installer.set_disabled([]);
    assert_eq!(listed(&installer).await, ["1.0.0"]);
}

/// A lazily built adapter loads its own type and passes every other one over.
#[tokio::test]
async fn a_typed_load_keeps_only_its_type() {
    let directory = tempfile::tempdir().expect("tempdir");
    let signing = SigningKey::from_bytes(&[59_u8; 32]);
    let installer = installer_with(&signing, directory.path());
    install(&installer, &signing, "1.0.0").await;

    let notifiers = installer
        .load_verified_of_type(&PluginType::Notifier)
        .await
        .expect("load the notifiers");
    assert!(notifiers.is_empty(), "the fixture is a resolver");
    let resolvers = installer
        .load_verified_of_type(&PluginType::Resolver)
        .await
        .expect("load the resolvers");
    assert_eq!(resolvers.len(), 1);
}
