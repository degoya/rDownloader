//! Each case of the analysis, counted (RD-1260-04): how many notifications a run of events
//! makes, decided on the payloads alone.

use rd_notify::{NotificationEvent, NotificationLanguage as L};
use serde_json::json;

use super::{
    captcha_notice, not_unpacked, package_failed_body, package_outcome, power_notice, queue_moment,
    queue_notice, storage_blocked, storage_notice, usenet_login_refused,
};

fn package(previous: Option<&str>, state: &str) -> serde_json::Value {
    json!({ "package_id": "p", "state": state, "previous": previous })
}

/// A package of fifty files finishing: the post-processing stages, the final write, a reorder
/// and a rename afterwards. One "Package finished".
#[test]
fn a_finished_package_is_one_notification_however_often_it_is_written() {
    let mut events = vec![package(Some("downloading"), "postprocessing")];
    events.extend((0..6).map(|_| package(Some("postprocessing"), "postprocessing")));
    events.push(package(Some("postprocessing"), "completed"));
    // The same state written again, and the events that name the package without a state.
    events.push(package(Some("completed"), "completed"));
    events.push(json!({ "package_id": "p", "reordered_downloads": 50 }));
    events.push(json!({ "renamed_packages": 1 }));
    let outcomes: Vec<_> = events.iter().filter_map(package_outcome).collect();
    assert_eq!(outcomes, vec![NotificationEvent::PackageCompleted]);
}

/// A package whose fifty files all failed: one "Package failed" naming the count, where it used
/// to stay `queued` and push nothing.
#[test]
fn a_package_of_failed_files_is_one_failure_with_the_count() {
    let failed = json!({
        "package_id": "p", "state": "failed", "previous": "queued", "files": 50, "failed_files": 50
    });
    assert_eq!(
        package_outcome(&failed),
        Some(NotificationEvent::PackageFailed)
    );
    assert_eq!(
        package_failed_body(&failed, "Holiday").say(L::En),
        "Holiday: 50 of 50 files failed."
    );
    let again = json!({ "package_id": "p", "state": "failed", "previous": "failed" });
    assert_eq!(package_outcome(&again), None);
    // A post-processing failure has no failed file to count.
    let unpack = json!({ "state": "failed", "files": 3, "failed_files": 0 });
    assert_eq!(
        package_failed_body(&unpack, "Holiday").say(L::En),
        "Holiday (failed)"
    );
}

/// A package whose archives wait for the unpack program is no "Package finished", and it is told
/// once (RD-1650-25). The run that unpacks it announces the finish.
#[test]
fn a_package_that_is_not_unpacked_is_one_failure() {
    let mut waiting = package(Some("postprocessing"), "completed");
    waiting["extraction_result"] = json!("not_unpacked");
    assert_eq!(
        package_outcome(&waiting),
        Some(NotificationEvent::PackageFailed)
    );
    assert!(not_unpacked(&waiting));
    waiting["previous"] = json!("completed");
    assert_eq!(package_outcome(&waiting), None);

    let mut unpacked = package(Some("postprocessing"), "completed");
    unpacked["extraction_result"] = json!("success");
    assert_eq!(
        package_outcome(&unpacked),
        Some(NotificationEvent::PackageCompleted)
    );
    // An upload that failed as well is a failure of its own.
    let failed = json!({ "state": "failed", "extraction_result": "not_unpacked" });
    assert!(!not_unpacked(&failed));
}

fn captcha(change: &str, waiting: usize) -> serde_json::Value {
    let pending: Vec<_> = (0..waiting)
        .map(|index| json!({ "id": format!("c{index}"), "host": "files.example" }))
        .collect();
    json!({ "pending": pending, "change": change })
}

/// Five captchas arriving one after another, two answered, three running out: one "waiting"
/// and one "not answered in time", where every change used to be one more "waiting".
#[test]
fn a_wave_of_captchas_is_one_start_and_one_end() {
    let events = [
        captcha("added", 1),
        captcha("added", 2),
        captcha("added", 3),
        captcha("added", 4),
        captcha("added", 5),
        captcha("settled", 4),
        captcha("settled", 3),
        captcha("expired", 2),
        captcha("expired", 1),
        captcha("expired", 0),
    ];
    let notices: Vec<_> = events
        .iter()
        .filter_map(captcha_notice)
        .map(|(title, body)| (title.say(L::En), body.say(L::En)))
        .collect();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert_eq!(notices[0].0, "A captcha is waiting");
    assert!(notices[0].1.contains("files.example"), "{}", notices[0].1);
    assert_eq!(notices[1].0, "Captcha not answered in time");
}

#[test]
fn a_captcha_answered_or_withdrawn_says_nothing() {
    for change in ["settled", "withdrawn"] {
        assert_eq!(captcha_notice(&captcha(change, 0)), None, "{change}");
    }
    // An event that names no change -- what every one looked like before -- is no notice.
    assert_eq!(captcha_notice(&json!({ "pending": [] })), None);
}

/// A sixty-second countdown is one "pending" and one end; the action running is not notified.
#[test]
fn a_countdown_is_one_start_and_its_end_is_named() {
    let now = rd_core::Timestamp::now();
    let runs_at = now + rd_core::SignedDuration::from_secs(60);
    let (title, body) = power_notice(
        &json!({ "state": "pending", "pending": "shutdown", "runs_at": runs_at }),
        now,
    )
    .expect("a countdown starting is news");
    assert_eq!(title.say(L::En), "Shutdown pending");
    let body = body.say(L::En);
    assert!(body.contains("in 60 seconds"), "{body}");
    let (title, _) = power_notice(
        &json!({ "state": "cancelled", "action": "standby", "reason": "cancelled" }),
        now,
    )
    .expect("a cancelled countdown is news");
    assert_eq!(title.say(L::En), "Standby cancelled");
    let (title, _) = power_notice(
        &json!({ "state": "cancelled", "action": "shutdown", "reason": "new_work" }),
        now,
    )
    .expect("a countdown called off is news");
    assert_eq!(title.say(L::En), "Shutdown called off");
    assert_eq!(
        power_notice(&json!({ "state": "running", "action": "shutdown" }), now),
        None
    );
    // The tick payload of before, without a state, is no notice.
    assert_eq!(
        power_notice(&json!({ "pending": "shutdown", "runs_at": runs_at }), now),
        None
    );
}

#[test]
fn a_storage_root_released_is_no_out_of_space() {
    assert!(storage_blocked(
        &json!({ "blocked": 1, "change": "blocked" })
    ));
    assert!(!storage_blocked(
        &json!({ "blocked": 0, "change": "released" })
    ));
    assert!(!storage_blocked(&json!({ "blocked": 1 })));
}

/// RD-1270-18: "Storage root out of space" names the root, as the event does.
#[test]
fn out_of_space_names_its_storage_root() {
    let (title, body) = storage_notice(&json!({
        "blocked": 1, "change": "blocked", "target": "fallback",
        "name": "Downloads", "path": "/srv/downloads"
    }))
    .expect("a block is notified");
    assert_eq!(title.say(L::En), "Storage root out of space: Downloads");
    assert_eq!(
        body.say(L::En),
        "Downloads (/srv/downloads) fell below its free-space threshold and takes no new work."
    );
    // A root no longer configured has no name: the general wording.
    let (title, _) =
        storage_notice(&json!({ "blocked": 1, "change": "blocked", "target": "x", "name": null }))
            .expect("still notified");
    assert_eq!(title.say(L::En), "Storage root out of space");
    assert!(
        storage_notice(&json!({ "blocked": 0, "change": "released", "name": "Downloads" }))
            .is_none()
    );
}

/// RD-1290-04: each `queue.state` is its moment, a pause says who set it.
#[test]
fn the_queue_s_moments_say_what_happened() {
    let (event, title, body) =
        queue_notice(&json!({ "state": "paused", "reason": "schedule" })).expect("a pause");
    assert_eq!(event, NotificationEvent::QueuePaused);
    assert_eq!(title.say(L::En), "Queue paused");
    assert_eq!(body.say(L::En), "The bandwidth schedule pauses the queue.");
    let (_, _, body) =
        queue_notice(&json!({ "state": "paused", "reason": "manual" })).expect("a pause");
    assert_eq!(body.say(L::En), "The queue was paused by hand.");
    assert_eq!(
        queue_moment(&json!({ "state": "resumed" })),
        Some(NotificationEvent::QueueResumed)
    );
    let (event, title, _) = queue_notice(&json!({ "state": "finished" })).expect("ran empty");
    assert_eq!(
        (event, title.say(L::En).as_str()),
        (NotificationEvent::QueueFinished, "Queue finished")
    );
    assert!(queue_notice(&json!({ "state": "busy" })).is_none());
    assert!(queue_notice(&json!({})).is_none());
}

/// RD-1480-11: no text of these shows an unfilled hole or stays English in another language, and
/// the English ones read as they did before there was a language.
#[test]
fn every_notice_is_said_in_every_language() {
    let now = rd_core::Timestamp::now();
    let runs_at = now + rd_core::SignedDuration::from_secs(60);
    let cancelled = |action: &str, reason: &str| {
        power_notice(
            &json!({ "state": "cancelled", "action": action, "reason": reason }),
            now,
        )
    };
    let pending = json!({ "state": "pending", "pending": "shutdown", "runs_at": runs_at });
    let soon = json!({ "state": "pending", "pending": "standby" });
    let texts: Vec<_> = [
        captcha_notice(&captcha("added", 1)),
        captcha_notice(&captcha("expired", 0)),
        power_notice(&pending, now),
        power_notice(&soon, now),
        cancelled("shutdown", "new_work"),
        cancelled("hibernate", "cancelled"),
        storage_notice(&json!({ "change": "blocked", "name": "Downloads" })),
        storage_notice(&json!({ "change": "blocked", "name": "Downloads", "path": "/srv" })),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert_eq!(texts.len(), 8, "{texts:?}");
    for (title, body) in &texts {
        for language in L::ALL {
            let said = format!("{} / {}", title.say(language), body.say(language));
            assert!(!said.contains('{'), "{language:?}: {said}");
            let english = format!("{} / {}", title.say(L::En), body.say(L::En));
            assert!(language == L::En || said != english, "{language:?}: {said}");
        }
    }
    let english: Vec<_> = texts[2..6]
        .iter()
        .map(|(_, body)| body.say(L::En))
        .collect();
    assert_eq!(
        english,
        [
            "The queue is done. Shutdown runs in 60 seconds unless you cancel it.",
            "The queue is done. Standby runs soon unless you cancel it.",
            "New work arrived, so the shutdown does not run.",
            "The power action countdown was cancelled.",
        ]
    );
}

/// A refused Usenet login names the server and what happens meanwhile, in every language; any
/// other change of a server says nothing (RD-1650-17).
#[test]
fn only_a_refused_usenet_login_is_an_account_that_needs_attention() {
    let (event, category, title, body) = usenet_login_refused(&json!({
        "resource": "usenet_login", "id": "s", "name": "Main", "login_refused": true
    }))
    .expect("a refused login notifies");
    assert_eq!(event, NotificationEvent::AccountInvalid);
    assert_eq!(category, None);
    for language in [L::De, L::En, L::Es, L::Fr] {
        assert!(title.say(language).contains("Main"));
        assert!(body.say(language).contains("Main"));
    }
    assert!(usenet_login_refused(&json!({ "resource": "usenet_server", "id": "s" })).is_none());
}
