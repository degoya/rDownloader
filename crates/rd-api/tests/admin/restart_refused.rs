//! An automatic restart that is refused at its start (beside `restart.rs`, whose helpers it uses).

use std::sync::{Arc, Mutex};

use crate::common::parked_harness;
use crate::plugin_versions::install_package;
use crate::restart::{by_hand, installed_as, set, switch_off};

use rd_api::restart_auto::{AutoRestarter, Tick};
use rd_api_core::restart_state::Relauncher;
use rd_core::{SignedDuration, Timestamp};
use rd_update::RestartPlan;
use serde_json::json;

/// RD-1650-21: a restart refused at its start is tried again once an hour and recorded once per
/// reason; one that works in the end is recorded as the restart it is.
#[tokio::test]
async fn a_refused_automatic_restart_is_recorded_once_and_tried_hourly() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    installed_as(
        &harness,
        directory.path(),
        rd_update::InstallKind::Portable,
        by_hand(),
    );
    let tries = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&tries);
    let failing: Relauncher = Arc::new(move |_: &RestartPlan| -> anyhow::Result<()> {
        *counted.lock().expect("tries") += 1;
        anyhow::bail!("the test refuses to start a relauncher")
    });
    harness
        .state
        .runtime
        .restart
        .use_environment(by_hand(), failing);
    set(&harness, json!({ "restart_when_needed": true })).await;
    install_package(directory.path(), "1.0.0");
    switch_off(&harness).await;

    let now = Timestamp::now();
    let mut restarter = AutoRestarter::default();
    restarter.tick(&harness.state, now).await;
    for minutes in 6..=130 {
        let tick = restarter
            .tick(&harness.state, now + SignedDuration::from_mins(minutes))
            .await;
        assert!(!matches!(tick, Tick::Started(_)), "minute {minutes}");
    }
    assert_eq!(*tries.lock().expect("tries"), 3, "at 6, 66 and 126 minutes");
    let recorded = async || {
        harness
            .database
            .query_audit_records(&rd_db::AuditQuery {
                limit: 500,
                ..rd_db::AuditQuery::default()
            })
            .await
            .expect("audit")
            .into_iter()
            .filter(|record| record.action == rd_core::AuditAction::ServiceStopRequested)
            .map(|record| record.outcome)
            .collect::<Vec<_>>()
    };
    assert_eq!(recorded().await, [rd_core::AuditOutcome::Failure]);

    let plans = installed_as(
        &harness,
        directory.path(),
        rd_update::InstallKind::Portable,
        by_hand(),
    );
    assert_eq!(
        restarter
            .tick(&harness.state, now + SignedDuration::from_mins(186))
            .await,
        Tick::Started("self".to_owned())
    );
    assert_eq!(plans.lock().expect("plans").len(), 1);
    assert!(recorded().await.contains(&rd_core::AuditOutcome::Success));
}
