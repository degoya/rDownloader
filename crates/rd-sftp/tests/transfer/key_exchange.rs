//! Which key exchange the runner completes with a server (RD-1580-22).

use rd_scheduler::RunOutcome;

use crate::{
    fixture_server::{Fixture, RemoteFile},
    support::{Harness, host_key, payload},
};

async fn is_reached_with(kex: russh::kex::Name) {
    let fixture = Fixture::start_with(vec![host_key()], None, vec![kex].into()).await;
    let harness = Harness::start_with(fixture).await;
    harness.allow_first_use_trust().await;
    harness
        .fixture
        .put("/srv/movie.bin", RemoteFile::new(payload()));
    let file = harness.queue("/srv/movie.bin", "movie.bin").await;
    let outcome = harness.run(&file).await;
    assert!(
        matches!(outcome, RunOutcome::Fetched { .. }),
        "{}: {outcome:?}",
        kex.as_ref()
    );
}

/// RD-1580-22: the hybrid key exchange is one the client really completes, and a server without
/// it is still served.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_reached_with_the_hybrid_key_exchange_and_without_it() {
    for kex in [russh::kex::MLKEM768X25519_SHA256, russh::kex::CURVE25519] {
        is_reached_with(kex).await;
    }
}

/// russh offers these no more by itself (0.67); a server that knows nothing else stays reachable.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_nothing_but_a_large_group_is_still_reached() {
    for kex in [
        russh::kex::DH_G15_SHA512,
        russh::kex::DH_G16_SHA512,
        russh::kex::DH_G17_SHA512,
        russh::kex::DH_G18_SHA512,
    ] {
        is_reached_with(kex).await;
    }
}
