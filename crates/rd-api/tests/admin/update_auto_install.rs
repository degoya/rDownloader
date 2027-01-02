//! The automatic install of an offered update (RD-1240-27), up to the hand-over.
//!
//! When it installs is `rd_update::auto_install`'s tests, with a clock and made-up moments. What
//! is checked here is the service's side: the setting and its window, the switch that does
//! nothing where the installation does not install itself, the install through the same steps as
//! the click, the audit record, and the notices before and after. The loop's look is called with
//! a clock of the test's own instead of waiting for it.

use crate::common;
use crate::updates::{ARTIFACT_BYTES, install_reaches, installable};

use axum::http::StatusCode;
use common::{get_json, post_json, put_json};
use rd_api::update_auto_install::{AutoInstaller, Tick};
use rd_core::{SignedDuration, Timestamp};
use rd_update::auto_install::Wait;
use serde_json::json;

/// Saves the settings document with `changes` over the current one.
async fn set(harness: &common::Harness, changes: serde_json::Value) -> serde_json::Value {
    let (_, mut settings) = get_json(&harness.router, "/api/v1/settings").await;
    // As in `updates`: the harness runs with the login off.
    settings["admin_login_disabled"] = json!(true);
    for (key, value) in changes.as_object().expect("object") {
        settings[key] = value.clone();
    }
    let (status, body) = put_json(&harness.router, "/api/v1/settings", settings).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// A rule that hears every update event, so the deliveries show what was announced.
async fn listen(harness: &common::Harness) {
    let (status, target) = post_json(
        &harness.router,
        "/api/v1/notifications/targets",
        json!({ "name": "hook", "kind": "webhook", "endpoint": "http://127.0.0.1:9/hook" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{target}");
    let (status, rule) = post_json(
        &harness.router,
        "/api/v1/notifications/rules",
        json!({
            "name": "updates",
            "target_id": target["id"],
            "events": ["update_available", "update_installed", "update_failed"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
}

async fn delivered(harness: &common::Harness) -> Vec<(rd_notify::NotificationEvent, String)> {
    harness
        .database
        .list_notification_deliveries(100)
        .await
        .expect("deliveries")
        .into_iter()
        .map(|delivery| (delivery.event, delivery.title))
        .collect()
}

/// Off by default and off it never installs; switched on, it waits out the quiet period and then
/// installs through the same steps as the click, recorded as the service's own and announced.
#[tokio::test]
async fn switched_on_it_installs_after_the_quiet_period_and_off_never() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, launched) = installable(
        directory.path(),
        rd_update::InstallKind::Portable,
        ARTIFACT_BYTES,
    )
    .await;
    listen(&harness).await;
    let (_, status) = get_json(&harness.router, "/api/v1/system/update").await;
    assert_eq!(status["auto_install"], false, "{status}");
    assert_eq!(status["installs_itself"], true, "{status}");

    let mut installer = AutoInstaller::default();
    let now = Timestamp::now();
    for minutes in [0, 10, 600] {
        let tick = installer
            .tick(&harness.state, now + SignedDuration::from_mins(minutes))
            .await;
        assert_eq!(tick, Tick::Waiting(Wait::Off));
    }
    assert!(launched.lock().expect("launched").is_empty());

    set(&harness, json!({ "update_auto_install": true })).await;
    let (_, status) = get_json(&harness.router, "/api/v1/system/update").await;
    assert_eq!(status["auto_install"], true, "{status}");
    let mut installer = AutoInstaller::default();
    assert_eq!(
        installer.tick(&harness.state, now).await,
        Tick::Waiting(Wait::Settling)
    );
    assert_eq!(
        installer
            .tick(&harness.state, now + SignedDuration::from_mins(6))
            .await,
        Tick::Started("99.0.0".to_owned())
    );
    install_reaches(&harness, "restarting").await;
    let journal = launched.lock().expect("launched")[0].clone();
    assert_eq!(journal.plan.target_version, "99.0.0");

    let started: Vec<_> = harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            limit: 50,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit")
        .into_iter()
        .filter(|record| record.action == rd_core::AuditAction::UpdateInstallStarted)
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    assert_eq!(
        started[0].details.get("automatic").map(String::as_str),
        Some("true"),
        "{started:?}"
    );
    assert_eq!(started[0].actor_kind, rd_core::AuditActorKind::System);
    let notices = delivered(&harness).await;
    assert!(
        notices.iter().any(|(event, title)| *event
            == rd_notify::NotificationEvent::UpdateAvailable
            && title.contains("Installing rDownloader 99.0.0")),
        "{notices:?}"
    );

    // An install under way is not started again; once taken back, it is announced once and the
    // version waits for a person.
    assert_eq!(
        installer
            .tick(&harness.state, now + SignedDuration::from_mins(7))
            .await,
        Tick::Waiting(Wait::Installing)
    );
    let mut ended = journal;
    ended
        .end(
            rd_update::install::Phase::RolledBack,
            "update.health_timeout",
            "the test says so",
        )
        .expect("end");
    install_reaches(&harness, "rolled_back").await;
    for minutes in [20, 30] {
        assert_eq!(
            installer
                .tick(&harness.state, now + SignedDuration::from_mins(minutes))
                .await,
            Tick::Waiting(Wait::FailedBefore)
        );
    }
    let failed = delivered(&harness)
        .await
        .into_iter()
        .filter(|(event, _)| *event == rd_notify::NotificationEvent::UpdateFailed)
        .count();
    assert_eq!(failed, 1);
    assert_eq!(launched.lock().expect("launched").len(), 1);
}

/// A package manager's installation is not installed by the switch; the status says so.
#[tokio::test]
async fn an_installation_that_does_not_install_itself_is_left_alone() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, launched) = installable(
        directory.path(),
        rd_update::InstallKind::Deb,
        ARTIFACT_BYTES,
    )
    .await;
    set(&harness, json!({ "update_auto_install": true })).await;
    let (_, status) = get_json(&harness.router, "/api/v1/system/update").await;
    assert_eq!(status["installs_itself"], false, "{status}");
    let mut installer = AutoInstaller::default();
    let now = Timestamp::now();
    for minutes in [0, 10] {
        assert_eq!(
            installer
                .tick(&harness.state, now + SignedDuration::from_mins(minutes))
                .await,
            Tick::Waiting(Wait::Unsupported)
        );
    }
    assert!(launched.lock().expect("launched").is_empty());
}

/// The window holds the install until it opens; an empty one is refused.
#[tokio::test]
async fn the_install_window_is_kept_and_validated() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, launched) = installable(
        directory.path(),
        rd_update::InstallKind::Portable,
        ARTIFACT_BYTES,
    )
    .await;
    let now = Timestamp::now();
    let clock = now.utc_datetime();
    let minute =
        u16::try_from(i32::from(clock.hour()) * 60 + i32::from(clock.minute())).expect("minute");
    let (_, settings) = get_json(&harness.router, "/api/v1/settings").await;
    let mut empty = settings.clone();
    empty["admin_login_disabled"] = json!(true);
    empty["update_auto_install_window"] = json!({ "start_minute": 180, "end_minute": 180 });
    let (status, body) = put_json(&harness.router, "/api/v1/settings", empty).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["code"], "settings.update_auto_install_window_invalid",
        "{body}"
    );

    // Opens an hour from now, in UTC, and closes an hour later.
    let saved = set(
        &harness,
        json!({
            "update_auto_install": true,
            "bandwidth_timezone": "UTC",
            "update_auto_install_window": {
                "start_minute": (minute + 60) % 1440,
                "end_minute": (minute + 120) % 1440
            }
        }),
    )
    .await;
    assert_eq!(
        saved["update_auto_install_window"]["start_minute"],
        (minute + 60) % 1440,
        "{saved}"
    );
    let mut installer = AutoInstaller::default();
    assert_eq!(
        installer.tick(&harness.state, now).await,
        Tick::Waiting(Wait::Settling)
    );
    assert_eq!(
        installer
            .tick(&harness.state, now + SignedDuration::from_mins(6))
            .await,
        Tick::Waiting(Wait::OutsideWindow)
    );
    assert_eq!(
        installer
            .tick(&harness.state, now + SignedDuration::from_mins(61))
            .await,
        Tick::Started("99.0.0".to_owned())
    );
    install_reaches(&harness, "restarting").await;
    assert_eq!(launched.lock().expect("launched").len(), 1);
}

/// RD-1650-21: an install refused at its start is tried again once an hour, and each version and
/// reason is in the audit log once.
#[tokio::test]
async fn a_refused_install_is_recorded_once_and_tried_hourly() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, launched) = installable(
        directory.path(),
        rd_update::InstallKind::Portable,
        ARTIFACT_BYTES,
    )
    .await;
    set(&harness, json!({ "update_auto_install": true })).await;
    // A file in the folder's place: nothing can be written into it, as root neither.
    let program = directory.path().join("program");
    std::fs::remove_dir_all(&program).expect("remove");
    std::fs::write(&program, b"no folder").expect("write");
    let refused = Tick::Refused("update.install_dir_not_writable".to_owned());

    let mut installer = AutoInstaller::default();
    let now = Timestamp::now();
    installer.tick(&harness.state, now).await;
    let mut tries = 0;
    for minutes in 6..=130 {
        let tick = installer
            .tick(&harness.state, now + SignedDuration::from_mins(minutes))
            .await;
        if tick == refused {
            tries += 1;
        } else {
            assert!(
                matches!(tick, Tick::Waiting(_)),
                "minute {minutes}: {tick:?}"
            );
        }
    }
    assert_eq!(tries, 3, "at the minutes 6, 66 and 126");
    let recorded = harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            limit: 500,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit")
        .into_iter()
        .filter(|record| record.action == rd_core::AuditAction::UpdateInstallStarted)
        .count();
    assert_eq!(recorded, 1);

    // The cause is gone: the next try installs.
    std::fs::remove_file(&program).expect("remove");
    std::fs::create_dir_all(&program).expect("folder");
    assert_eq!(
        installer
            .tick(&harness.state, now + SignedDuration::from_mins(186))
            .await,
        Tick::Started("99.0.0".to_owned())
    );
    install_reaches(&harness, "restarting").await;
    assert_eq!(launched.lock().expect("launched").len(), 1);
}

/// RD-1650-26: a disk without room for the copy of the database and the way back refuses the
/// install before anything is written, whoever asks, and says how much is missing.
#[cfg(unix)]
#[tokio::test]
async fn a_disk_without_room_for_the_way_back_refuses_the_install_and_names_the_bytes() {
    // More than twice this is free on no disk a test runs on. The database's own journal has a
    // hole of it at its end, which takes no space and which SQLite never reads.
    const JOURNAL_BYTES: u64 = 8 << 40;
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, launched) = installable(
        directory.path(),
        rd_update::InstallKind::Portable,
        ARTIFACT_BYTES,
    )
    .await;
    set(&harness, json!({ "update_auto_install": true })).await;
    let mut installer = AutoInstaller::default();
    let now = Timestamp::now();
    installer.tick(&harness.state, now).await;
    let mut journal = harness.database.path().as_os_str().to_owned();
    journal.push("-wal");
    std::fs::OpenOptions::new()
        .write(true)
        .open(journal)
        .expect("the database's journal")
        .set_len(JOURNAL_BYTES)
        .expect("a hole");

    let (status, body) =
        post_json(&harness.router, "/api/v1/system/update/install", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "update.not_enough_space", "{body}");
    let bytes = |name: &str| -> u64 {
        body["params"][name]
            .as_str()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("no {name}: {body}"))
    };
    assert!(bytes("needed") > 2 * JOURNAL_BYTES, "{body}");
    assert!(bytes("available") < bytes("needed"), "{body}");
    assert_eq!(
        installer
            .tick(&harness.state, now + SignedDuration::from_mins(6))
            .await,
        Tick::Refused("update.not_enough_space".to_owned())
    );

    // Nothing was begun: no install to follow, no copy, no download.
    let (_, status) = get_json(&harness.router, "/api/v1/system/update").await;
    assert!(status["install"].is_null(), "{status}");
    let data = harness.state.admin.updates.data_dir();
    assert!(!data.join("pre-update").exists());
    // The history of the updates lies there from the first start on, and nothing else.
    let begun: Vec<_> = std::fs::read_dir(rd_update::install::update_dir(&data))
        .expect("the history's folder")
        .map(|entry| entry.expect("entry").file_name())
        .filter(|name| name != "history.json")
        .collect();
    assert!(begun.is_empty(), "{begun:?}");
    assert!(launched.lock().expect("launched").is_empty());
}
