//! What the vault does when the disk takes no more bytes (RD-1650-03).

use crate::{ExposeSecret, SecretStore, master_key_from};

/// RD-1650-03: a secret the disk did not take is an error, and what was stored under the
/// reference before stays readable.
#[tokio::test]
async fn a_secret_the_disk_did_not_take_leaves_the_old_value() {
    if rd_testkit::full_disk::in_own_process(
        "full_disk_tests::a_secret_the_disk_did_not_take_leaves_the_old_value",
    ) {
        return;
    }
    let directory = tempfile::tempdir().expect("tempdir");
    let vault = directory.path().join("vault");
    let store = SecretStore::open(vault.clone()).await.expect("store");
    let reference = SecretStore::new_reference();
    store
        .put_at(&reference, "old".to_owned().into())
        .await
        .expect("put");
    let entries = || std::fs::read_dir(&vault).expect("list").count();
    let before = entries();

    rd_testkit::full_disk::files_end_at(0);
    store
        .put_at(&reference, "new".to_owned().into())
        .await
        .expect_err("the value never reached the disk");
    assert_eq!(
        store.get(&reference).await.expect("get").expose_secret(),
        "old"
    );
    assert_eq!(entries(), before, "the unfinished file is gone");
}

/// RD-1650-03: a master key the disk did not take ends the start and leaves no file behind, which
/// the next start would refuse as a damaged key.
#[tokio::test]
async fn a_master_key_the_disk_did_not_take_leaves_no_file() {
    if rd_testkit::full_disk::in_own_process(
        "full_disk_tests::a_master_key_the_disk_did_not_take_leaves_no_file",
    ) {
        return;
    }
    let directory = tempfile::tempdir().expect("tempdir");
    rd_testkit::full_disk::files_end_at(0);
    master_key_from(directory.path(), None)
        .await
        .expect_err("the key never reached the disk");
    assert!(!directory.path().join("master.key").exists());
}
