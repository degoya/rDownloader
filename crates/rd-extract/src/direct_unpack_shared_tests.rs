//! RD-1650-04: the staging directory of another package's direct unpack in the same folder.

use std::path::Path;

use rd_core::PackageId;

use super::{DIRECT_STAGING_PREFIX, sweep};
use crate::tests::extraction_inner;

#[tokio::test]
async fn a_direct_unpack_of_another_package_in_the_folder_is_not_swept() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(temp.path().join("extract.sqlite"))
        .await
        .expect("database");
    let inner = extraction_inner(&database, temp.path());
    let folder = temp.path().join("dl");
    let staging = folder.join(format!("{DIRECT_STAGING_PREFIX}0199"));
    std::fs::create_dir_all(&staging).expect("staging");
    let (own, other) = (PackageId::new(), PackageId::new());
    let register = async |folder: &Path| {
        let volume = folder.join("set.part1.rar");
        inner
            .direct
            .claim(other, &volume, || tokio::spawn(async { None }))
            .await;
    };
    // Its folder by another path; the names alone say nothing.
    register(&folder.join("..").join("dl")).await;

    sweep(&inner, own, &folder, &[]).await;
    assert!(staging.is_dir(), "the other package still unpacks");

    // The other one unpacks somewhere else.
    inner.direct.settle(other, true).await;
    let elsewhere = temp.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("folder");
    register(&elsewhere).await;
    sweep(&inner, own, &folder, &[]).await;
    assert!(!staging.exists(), "left behind by a stop");
}
