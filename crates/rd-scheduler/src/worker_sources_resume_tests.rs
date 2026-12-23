//! RD-1620-07 for a download with several sources: its recorded chunks are planned again when
//! the `.part` they describe is gone.
//!
//! The attempt is entered behind its probe, because the address rule isolates every source on
//! this machine; the plan, the check and the transfer are the ones it runs.

use rd_core::DownloadState;
use rd_http::SourceEndpoint;
use tokio_util::sync::CancellationToken;

use super::{build_replay_client, plan_transfer, transfer};
use crate::pattern_server::{
    PatternServer, SIZE, assert_intact, file_spec, half_loaded, package_of, scheduler, until,
};

#[tokio::test]
async fn a_set_whose_part_file_is_gone_is_fetched_whole() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let link = server.link("release.bin");
    let set = rd_core::SourceSet::checked(
        [(link.to_string(), None, None)],
        Some(SIZE as u64),
        &[],
        None,
    )
    .expect("set");
    let spec = crate::FileSpec {
        source_set: Some(Box::new(set)),
        ..file_spec("release.bin", &link)
    };
    let (files, folder) = package_of(&scheduler, directory.path(), vec![spec]).await;
    let part = half_loaded(&database, &files[0], &folder, &server.payload).await;
    tokio::fs::remove_file(&part).await.expect("delete");
    let file = crate::common::row(&database, files[0].id).await;
    let endpoints = vec![SourceEndpoint {
        position: 0,
        url: link,
        headers: Vec::new(),
        credential_withheld: false,
        via: None,
    }];
    let network = build_replay_client(&scheduler, &file, None, None)
        .await
        .expect("client");
    let std::ops::ControlFlow::Continue(plan) =
        plan_transfer(&scheduler, &file, SIZE as u64, &endpoints)
            .await
            .expect("plan")
    else {
        panic!("the plan was refused");
    };

    transfer(
        &scheduler,
        &file,
        network,
        SIZE as u64,
        endpoints,
        plan,
        CancellationToken::new(),
    )
    .await
    .expect("transfer");

    until(&database, file.id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}
