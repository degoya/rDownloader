//! Tests for [`super`]: a package of a backup passes exactly when an install would take it.

use std::path::Path;

use rd_sign::SigningKey;

use super::*;
use crate::{public_key_base64, tests::fixture_manifest};

const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";

fn signing() -> SigningKey {
    SigningKey::from_bytes(&[33; 32])
}

fn trusting() -> PluginVerifier {
    let verifier = PluginVerifier::new(false);
    verifier
        .trust_key_base64("fixture-v1".to_owned(), &public_key_base64(&signing()))
        .expect("trust");
    verifier
}

/// Writes the fixture package as an install lays it out; `edit` changes its manifest before it is
/// signed. Its folder.
fn lay_out(root: &Path, edit: impl FnOnce(String) -> String) -> std::path::PathBuf {
    let manifest = edit(fixture_manifest(&public_key_base64(&signing())));
    let header: ManifestHeader = toml::from_str(&manifest).expect("header");
    let folder = root.join(header.id.to_string()).join(&header.version);
    std::fs::create_dir_all(&folder).expect("folder");
    let digest = package_digest(manifest.as_bytes(), EMPTY_COMPONENT, &[]);
    for (name, bytes) in [
        ("manifest.toml", manifest.as_bytes()),
        ("component.wasm", EMPTY_COMPONENT),
        (
            "signature.ed25519",
            rd_sign::sign_detached(&signing(), &digest).as_bytes(),
        ),
    ] {
        std::fs::write(folder.join(name), bytes).expect("member");
    }
    folder
}

fn verdict_of(root: &Path, verifier: &PluginVerifier) -> BackupVerdict {
    let judged = judge_backup_packages(root, verifier).expect("judge");
    assert_eq!(judged.len(), 1, "{judged:?}");
    judged[0].verdict
}

#[test]
fn a_package_an_install_takes_is_accepted_and_named() {
    let root = tempfile::tempdir().expect("temp");
    let folder = lay_out(root.path(), |manifest| manifest);
    let judged = judge_backup_packages(root.path(), &trusting()).expect("judge");
    assert_eq!(judged[0].verdict, BackupVerdict::Accepted);
    assert_eq!(judged[0].name, "Fixture");
    assert_eq!(judged[0].version, "1.2.3");
    assert_eq!(root.path().join(&judged[0].folder), folder);
}

#[test]
fn an_unknown_key_a_withdrawn_key_and_a_withdrawn_package_are_told_apart() {
    let root = tempfile::tempdir().expect("temp");
    lay_out(root.path(), |manifest| manifest);
    assert_eq!(
        verdict_of(root.path(), &PluginVerifier::new(false)),
        BackupVerdict::Untrusted
    );
    let verifier = trusting();
    verifier
        .withdraw_key(&key_fingerprint(&signing().verifying_key()))
        .expect("withdraw");
    assert_eq!(verdict_of(root.path(), &verifier), BackupVerdict::Withdrawn);
    let verifier = trusting();
    let manifest = fixture_manifest(&public_key_base64(&signing()));
    verifier
        .revoke_package_digest(package_digest(manifest.as_bytes(), EMPTY_COMPONENT, &[]))
        .expect("revoke");
    assert_eq!(verdict_of(root.path(), &verifier), BackupVerdict::Withdrawn);
}

#[test]
fn a_changed_an_unsigned_and_a_misplaced_package_are_refused() {
    for change in [
        "component",
        "signature gone",
        "manifest gone",
        "other folder",
    ] {
        let root = tempfile::tempdir().expect("temp");
        let folder = lay_out(root.path(), |manifest| manifest);
        match change {
            "component" => {
                std::fs::write(folder.join("component.wasm"), b"\0asm\x0d\0\x01\0\0")
                    .expect("write");
            }
            "signature gone" => {
                std::fs::remove_file(folder.join("signature.ed25519")).expect("remove");
            }
            "manifest gone" => {
                std::fs::remove_file(folder.join("manifest.toml")).expect("remove");
            }
            _ => std::fs::rename(&folder, folder.with_file_name("9.9.9")).expect("rename"),
        }
        assert_eq!(
            verdict_of(root.path(), &trusting()),
            BackupVerdict::Invalid,
            "{change}"
        );
    }
}

#[test]
fn a_package_for_another_program_is_incompatible_not_refused() {
    let root = tempfile::tempdir().expect("temp");
    lay_out(root.path(), |manifest| {
        manifest.replace("manifest_version = 3", "manifest_version = 2")
    });
    assert_eq!(
        verdict_of(root.path(), &trusting()),
        BackupVerdict::Incompatible
    );
    let root = tempfile::tempdir().expect("temp");
    lay_out(root.path(), |manifest| {
        manifest.replace("[metadata]", "[metadata]\nmin_app_version = \"999.0.0\"")
    });
    assert_eq!(
        verdict_of(root.path(), &trusting()),
        BackupVerdict::Incompatible
    );
}

/// A backup's list of trusted keys cannot put its own key in place of a known one.
#[test]
fn a_stored_key_does_not_take_the_id_of_another() {
    let verifier = trusting();
    let other = public_key_base64(&SigningKey::from_bytes(&[34; 32]));
    let add = |id: &str, key: &str| verifier.add_key_base64(id.to_owned(), key).expect("key");
    assert!(!add("fixture-v1", &other));
    assert!(add("fixture-v1", &public_key_base64(&signing())));
    assert!(add("other-v1", &other));
    let drop = |id: &str, key: &str| verifier.revoke_key_base64(id, key).expect("key");
    assert!(
        !drop("fixture-v1", &other),
        "a row under the id of another key"
    );
    assert!(drop("other-v1", &other));
    let root = tempfile::tempdir().expect("temp");
    lay_out(root.path(), |manifest| manifest);
    assert_eq!(verdict_of(root.path(), &verifier), BackupVerdict::Accepted);
}
