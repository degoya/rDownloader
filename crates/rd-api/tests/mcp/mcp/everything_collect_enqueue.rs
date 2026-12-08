//! RD-1540-04: `collect_links` with `enqueue` queues the way the REST intake's flag does -- once
//! the check is done, the links that came out online, paused when asked.
//!
//! The links name a host that does not resolve: the check cannot reach it, which it reports as
//! unknown, and unknown is stored as online -- the state a hand-over queues by itself. An agent's
//! links keep to the address rule, so a loopback server would never be asked.

use super::{API_BEARER, handshake, installation_parts, ok};

#[tokio::test]
async fn collected_links_with_enqueue_reach_the_queue_paused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let collected = ok(
        &router,
        &session,
        "collect_links",
        serde_json::json!({
            "text": "https://files.example.invalid/first.bin\nhttps://files.example.invalid/second.bin",
            "package_name": "Straight through",
            "enqueue": true,
            "start_paused": true
        }),
    )
    .await;
    assert!(collected["batch_id"].is_string(), "{collected}");

    // The downloads appear while the enqueue still holds its links (`resolving`); the hand-over
    // is done once every link is marked enqueued as well.
    let rows = crate::common::eventually_ok(
        crate::common::WAIT,
        "the collected links never reached the queue",
        || {
            let database = database.clone();
            async move {
                let rows = database.list_downloads().await.expect("downloads");
                let candidates = database.list_candidates().await.expect("candidates");
                let handed_on = candidates
                    .iter()
                    .all(|candidate| candidate.state == rd_core::LinkCandidateState::Enqueued);
                if rows.len() == 2 && handed_on {
                    Ok(rows)
                } else {
                    Err(format!("{} downloads, links {candidates:?}", rows.len()))
                }
            }
        },
    )
    .await;
    for row in &rows {
        assert_eq!(row.state, rd_core::DownloadState::Paused, "{row:?}");
    }
}
