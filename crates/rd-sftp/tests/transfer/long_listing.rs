//! Where the reading of a directory ends when the server keeps naming entries (RD-1630-05).

use std::sync::atomic::Ordering;

use rd_core::{ListingLimit, MAX_REMOTE_ENTRIES, RemoteTarget};
use rd_sftp::Probed;

use crate::{fixture_server::Behaviour, support::Harness};

/// How many names one READDIR reply carries here, as OpenSSH's do.
const BATCH: usize = 100;

/// Probes a directory whose first `replies` READDIR replies hold `names`, and returns the
/// outcome with the number of replies the client asked for.
async fn probe(names: &'static [&'static str], replies: usize) -> (Probed, usize) {
    let harness = Harness::start().await;
    harness.allow_first_use_trust().await;
    harness.fixture.put_directory("/srv");
    harness.fixture.set_behaviour(Behaviour {
        long_listing: Some((names, replies)),
        ..Behaviour::default()
    });
    let credential = harness.credential().await;
    let link = format!("sftp://127.0.0.1:{}/srv", harness.fixture.port);
    let target = RemoteTarget::parse(&link.parse().expect("url")).expect("target");
    let (probed, _) = harness
        .service
        .probe(&target, Some(credential), None)
        .await
        .expect("probe");
    (probed, harness.fixture.readdirs.load(Ordering::SeqCst))
}

/// The bound holds while the directory is read, not once all of it is in memory.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_directory_is_cut_where_a_review_ends() {
    let (probed, asked) = probe(&["a.bin"; BATCH], 600).await;
    match probed {
        Probed::Resolved(listing) => {
            assert_eq!(listing.entries.len(), MAX_REMOTE_ENTRIES);
            assert_eq!(listing.truncated, Some(ListingLimit::EntryCount));
        }
        Probed::Failed(failure) => panic!("{failure:?}"),
    }
    assert!(
        asked <= MAX_REMOTE_ENTRIES / BATCH + 1,
        "{asked} replies were read for a review of {MAX_REMOTE_ENTRIES}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_directory_that_names_nothing_usable_is_refused() {
    let (probed, asked) = probe(&[".."; BATCH], 600).await;
    match probed {
        Probed::Failed(failure) => {
            assert_eq!(failure.code.as_deref(), Some(rd_sftp::LISTING_TOO_LARGE));
            assert!(!failure.category.is_retryable());
        }
        Probed::Resolved(listing) => panic!(
            "{} entries after {asked} replies, and not a word about the rest",
            listing.entries.len()
        ),
    }
    assert!(asked < 600, "{asked} replies were read");
}

/// A reply carries at least one name; a server that sends none, again and again, is not asked on.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_reply_ends_the_directory() {
    let (probed, asked) = probe(&[], 600).await;
    match probed {
        Probed::Resolved(listing) => {
            assert!(listing.entries.is_empty());
            assert_eq!(listing.truncated, None);
        }
        Probed::Failed(failure) => panic!("{failure:?}"),
    }
    assert_eq!(asked, 1);
}

/// Exactly as many entries as a review holds is a whole listing.
#[tokio::test(flavor = "multi_thread")]
async fn a_directory_as_large_as_a_review_is_whole() {
    let (probed, _) = probe(&["a.bin"; BATCH], MAX_REMOTE_ENTRIES / BATCH).await;
    match probed {
        Probed::Resolved(listing) => {
            assert_eq!(listing.entries.len(), MAX_REMOTE_ENTRIES);
            assert_eq!(listing.truncated, None);
        }
        Probed::Failed(failure) => panic!("{failure:?}"),
    }
}
