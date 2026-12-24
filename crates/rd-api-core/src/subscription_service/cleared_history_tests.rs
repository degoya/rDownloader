//! Polling after "Clear completed history" (RD-1650-30): an automatic subscription does not load
//! again what it had, and one that is reviewed offers it again without loading anything.

use rd_core::{BacklogPolicy, SubscriptionMode};

use super::take_tests::{Fixture, fixture_in};

const CAP: usize = rd_core::MAX_ITEMS_PER_POLL;

impl Fixture {
    async fn clear(&self) {
        self.database
            .clear_subscription_history(self.id)
            .await
            .expect("clear");
    }

    /// The links the LinkGrabber got.
    async fn handed_over(&self) -> usize {
        self.database
            .list_candidates()
            .await
            .expect("candidates")
            .len()
    }
}

#[tokio::test]
async fn an_automatic_subscription_does_not_load_again_what_was_cleared() {
    let fixture = fixture_in(SubscriptionMode::AutoQueue, BacklogPolicy::FromNow).await;
    fixture.poll(0..3).await;
    assert_eq!(fixture.poll(0..5).await.0, 2);
    assert_eq!(fixture.handed_over().await, 2);

    fixture.clear().await;

    // Neither the two it loaded nor the three that were its past.
    assert_eq!(fixture.poll(0..5).await, (0, 0));
    assert_eq!(fixture.handed_over().await, 2);
    assert_eq!(fixture.poll(0..6).await, (1, 0), "news still arrives");
    assert_eq!(fixture.handed_over().await, 3);
    fixture.service.shutdown();
}

/// What is remembered takes no place among the entries one poll takes.
#[tokio::test]
async fn a_long_list_that_was_cleared_does_not_hold_up_what_is_new() {
    let fixture = fixture_in(SubscriptionMode::AutoQueue, BacklogPolicy::FromNow).await;
    let past = CAP + 100;
    fixture.poll(0..past).await;
    fixture.clear().await;

    assert_eq!(fixture.poll(0..past + 3).await, (3, 0));
    fixture.service.shutdown();
}

#[tokio::test]
async fn a_reviewed_subscription_offers_it_again_and_loads_nothing() {
    let fixture = fixture_in(SubscriptionMode::Review, BacklogPolicy::FromNow).await;
    fixture.poll(0..3).await;
    fixture.clear().await;

    assert_eq!(fixture.poll(0..3).await, (3, 0));
    assert_eq!(fixture.pending().await, 3);
    assert_eq!(fixture.handed_over().await, 0);
    fixture.service.shutdown();
}
