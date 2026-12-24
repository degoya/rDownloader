//! RD-1640-02: what the next start makes of links a stop left in the middle of a check or of
//! an enqueue. Nobody has an answer about them, so none of them may come back as `online`.

use rd_core::{CandidateMessage, IngressSource, LinkCandidate, LinkCandidateState};

use super::temp_database;
use crate::{Database, NewCollectorBatch};

const INTERRUPTED: &str = "collector.check_interrupted";

/// One paste of `urls`; every fresh link starts in `checking`.
async fn paste(database: &Database, urls: &[&str]) -> Vec<LinkCandidate> {
    let (_, _, candidates) = database
        .add_collector_batch(NewCollectorBatch {
            package_hints: Vec::new(),
            mirror_hints: Vec::new(),
            source: IngressSource::Manual,
            source_label: None,
            package_name: Some("Release".to_owned()),
            password: None,
            passwords: Vec::new(),
            category_id: None,
            priority: None,
            urls: urls.iter().map(|url| url.parse().expect("url")).collect(),
            providers: vec![None; urls.len()],
            file_names: Vec::new(),
            sizes: Vec::new(),
            requests: Vec::new(),
            body_refs: Vec::new(),
            auto_check: true,
            source_attributes: Vec::new(),
        })
        .await
        .expect("batch");
    candidates
}

async fn stored(database: &Database, candidate: &LinkCandidate) -> LinkCandidate {
    database
        .get_candidate(candidate.id)
        .await
        .expect("read")
        .expect("row")
}

#[tokio::test]
async fn a_check_cut_off_by_a_stop_leaves_the_link_unknown() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let candidates = paste(&database, &["https://hoster.example/file/1"]).await;
    assert_eq!(candidates[0].state, LinkCandidateState::Checking);

    database.recover_interrupted().await.expect("recovery");

    let row = stored(&database, &candidates[0]).await;
    assert_eq!(row.state, LinkCandidateState::Unsupported);
    assert_eq!(row.error_code.as_deref(), Some(INTERRUPTED));
    assert!(row.error.is_some(), "the English fallback is there too");
    assert!(
        row.checked_at.is_some(),
        "who waits for the check must see that it is over"
    );
    assert!(
        row.goes_unasked(),
        "it is taken along like any unknown link"
    );
    let claimed = database
        .claim_package_for_enqueue(row.package_id.expect("package"), None)
        .await
        .expect("the package is not busy any more");
    assert_eq!(claimed.len(), 1);
}

/// That nothing here downloads a link is about the installation, not about the check that was
/// cut off, so it stays and the link is still not taken along unasked.
#[tokio::test]
async fn a_cut_off_check_keeps_that_nothing_here_downloads_the_link() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let candidates = paste(&database, &["https://hoster.example/file/1"]).await;
    let id = candidates[0].id;
    let message = CandidateMessage::coded(rd_core::CODE_CHECK_NO_SOURCE, "No source");
    database
        .mark_candidate_unsupported(id, message, None)
        .await
        .expect("mark");
    database
        .claim_candidates_for_check(vec![id])
        .await
        .expect("claim");

    database.recover_interrupted().await.expect("recovery");

    let row = stored(&database, &candidates[0]).await;
    assert_eq!(row.state, LinkCandidateState::Unsupported);
    assert_eq!(
        row.error_code.as_deref(),
        Some(rd_core::CODE_CHECK_NO_SOURCE)
    );
    assert!(!row.goes_unasked());
}

/// A duplicate is checked as well, and an unknown answer leaves it a duplicate; so does none.
#[tokio::test]
async fn a_duplicate_whose_check_was_cut_off_stays_a_duplicate() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let first = paste(&database, &["https://hoster.example/file/1"]).await;
    let second = paste(&database, &["https://hoster.example/file/1"]).await;
    assert_eq!(second[0].state, LinkCandidateState::Duplicate);
    database
        .claim_candidates_for_check(vec![first[0].id, second[0].id])
        .await
        .expect("claim");

    database.recover_interrupted().await.expect("recovery");

    let original = stored(&database, &first[0]).await;
    assert_eq!(original.state, LinkCandidateState::Unsupported);
    let duplicate = stored(&database, &second[0]).await;
    assert_eq!(duplicate.state, LinkCandidateState::Duplicate);
    assert_eq!(duplicate.error_code.as_deref(), Some(INTERRUPTED));
    assert!(!duplicate.goes_unasked());
}

/// RD-1650-15: a check that starts while another one runs is no reason to forget either.
#[tokio::test]
async fn a_second_check_during_the_first_keeps_the_duplicate() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let first = paste(&database, &["https://hoster.example/file/1"]).await;
    let second = paste(&database, &["https://hoster.example/file/1"]).await;
    let both = vec![first[0].id, second[0].id];
    database
        .claim_candidates_for_check(both.clone())
        .await
        .expect("first claim");

    let claimed = database
        .claim_candidates_for_check(both)
        .await
        .expect("second claim");

    // What each is restored to after the check: the original was never a duplicate.
    assert_eq!(claimed[0].state, LinkCandidateState::Checking);
    assert_eq!(claimed[1].state, LinkCandidateState::Duplicate);
    for candidate in [&first[0], &second[0]] {
        assert_eq!(
            stored(&database, candidate).await.state,
            LinkCandidateState::Checking,
            "the first check is still running"
        );
    }
    // The second one is through before the first.
    let online = rd_core::LinkCheckResult {
        url: second[0].url.clone(),
        status: rd_core::LinkStatus::Online,
        file_name: None,
        size: None,
        media: None,
    };
    let was_duplicate = claimed[1].state == LinkCandidateState::Duplicate;
    database
        .record_candidate_check(second[0].id, Some(online), None, was_duplicate, None)
        .await
        .expect("record");
    assert_eq!(
        stored(&database, &second[0]).await.state,
        LinkCandidateState::Duplicate
    );
}

/// The same fault on the other short-lived state: an enqueue claims unknown links too.
#[tokio::test]
async fn an_unknown_link_stays_unknown_when_its_enqueue_was_cut_off() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let candidates = paste(
        &database,
        &[
            "https://hoster.example/file/1",
            "https://hoster.example/file/2",
        ],
    )
    .await;
    let message = CandidateMessage::coded("collector.check_not_possible", "Nobody could check");
    database
        .mark_candidate_unsupported(candidates[0].id, message, None)
        .await
        .expect("mark");
    database
        .record_candidate_check(
            candidates[1].id,
            Some(rd_core::LinkCheckResult {
                url: candidates[1].url.clone(),
                status: rd_core::LinkStatus::Online,
                file_name: None,
                size: None,
                media: None,
            }),
            None,
            false,
            None,
        )
        .await
        .expect("record");
    let package = candidates[0].package_id.expect("package");
    let claimed = database
        .claim_package_for_enqueue(package, None)
        .await
        .expect("claim");
    assert_eq!(claimed.len(), 2);

    database.recover_interrupted().await.expect("recovery");

    let unknown = stored(&database, &candidates[0]).await;
    assert_eq!(unknown.state, LinkCandidateState::Unsupported);
    assert_eq!(
        unknown.error_code.as_deref(),
        Some("collector.check_not_possible")
    );
    let online = stored(&database, &candidates[1]).await;
    assert_eq!(online.state, LinkCandidateState::Online);
    assert_eq!(online.error_code, None);
}
