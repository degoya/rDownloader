//! Check jobs that wait for their turn at a hoster (RD-1640-02): whom they hold up, when they are
//! over, and what they still ask once the setting went off.

use super::*;

/// Waits until `resolver` was asked for `count` checks.
async fn asked(resolver: &Arc<StandIn>, count: usize) {
    common::eventually(common::WAIT, "the checks never came", || async move {
        (resolver.checks() >= count).then_some(())
    })
    .await;
}

/// Another link of [`LINK`]'s hoster.
fn numbered(number: usize) -> String {
    format!("https://rapidgator.net/file/{number:016}/part{number}.rar.html")
}

/// The state of every link once `count` of them have been checked.
async fn states(harness: &common::Harness, count: usize) -> Vec<LinkCandidateState> {
    let database = &harness.database;
    common::eventually(common::WAIT, "not every link was checked", || async move {
        let states: Vec<_> = database
            .list_candidates()
            .await
            .expect("candidates")
            .into_iter()
            .filter(|link| link.checked_at.is_some() && link.state != LinkCandidateState::Checking)
            .map(|link| link.state)
            .collect();
        (states.len() == count).then_some(states)
    })
    .await
}

/// The download rows once there are at least `count` of them.
async fn queued(harness: &common::Harness, count: usize) -> Vec<serde_json::Value> {
    let router = &harness.router;
    common::eventually(common::WAIT, "the links were never queued", || async move {
        let (_, rows) = common::get_json(router, "/api/v1/downloads").await;
        let rows = rows.as_array()?.clone();
        (rows.len() >= count).then_some(rows)
    })
    .await
}

/// Ten hand-overs of one hoster, more than there are places for check jobs, wait for each other
/// and for nobody else.
#[tokio::test]
async fn a_silent_hoster_holds_up_only_its_own_links() {
    let hold = Arc::new(Semaphore::new(0));
    let refusing =
        StandIn::multihoster("testdebrid", 81, Answer::Refused("link.check_unsupported"));
    let other = StandIn::other_multihoster(82);
    let hoster = StandIn::silent_hoster(&hold);
    let setup = setup(&[&refusing, &other], Some(&hoster)).await;
    for number in 0..10 {
        hand_over_link(&setup.harness, &numbered(number), false).await;
    }
    asked(&hoster, 1).await;

    hand_over_link(&setup.harness, OTHER_LINK, false).await;

    assert_eq!(
        states(&setup.harness, 1).await,
        [LinkCandidateState::Online],
        "the other hoster's link is through while the first hoster is silent"
    );
    assert_eq!(hoster.checks(), 1, "one job at a time asks a hoster");
    hold.add_permits(10);
    assert_eq!(
        states(&setup.harness, 11).await,
        [LinkCandidateState::Online; 11]
    );
}

/// The hand-over goes on when its check is really over, not when it starts to wait.
#[tokio::test]
async fn a_hand_over_is_queued_only_after_its_hoster_answered() {
    let hold = Arc::new(Semaphore::new(0));
    let refusing =
        StandIn::multihoster("testdebrid", 83, Answer::Refused("link.check_unsupported"));
    let other = StandIn::other_multihoster(84);
    let hoster = StandIn::silent_hoster(&hold);
    let setup = setup(&[&refusing, &other], Some(&hoster)).await;
    hand_over(&setup.harness, true).await;
    asked(&hoster, 1).await;

    hand_over_link(&setup.harness, OTHER_LINK, true).await;

    let rows = queued(&setup.harness, 1).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["source"], OTHER_LINK, "{rows:?}");
    hold.add_permits(1);
    let rows = queued(&setup.harness, 2).await;
    assert!(rows.iter().any(|row| row["source"] == LINK), "{rows:?}");
}

/// Switched off while a job waits for its turn: that job asks nobody any more.
#[tokio::test]
async fn a_waiting_check_asks_no_hoster_after_the_switch_went_off() {
    let hold = Arc::new(Semaphore::new(0));
    let refusing =
        StandIn::multihoster("testdebrid", 85, Answer::Refused("link.check_unsupported"));
    let hoster = StandIn::silent_hoster(&hold);
    let setup = setup(&[&refusing], Some(&hoster)).await;
    for number in 0..2 {
        hand_over_link(&setup.harness, &numbered(number), false).await;
    }
    asked(&refusing, 2).await;
    asked(&hoster, 1).await;

    switch_off(&setup.harness).await;
    hold.add_permits(2);

    let states = states(&setup.harness, 2).await;
    assert!(states.contains(&LinkCandidateState::Online), "{states:?}");
    assert!(
        states.contains(&LinkCandidateState::Unsupported),
        "{states:?}"
    );
    assert_eq!(hoster.checks(), 1);
}
