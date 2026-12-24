//! The operational notices' keys and the account check's reading (RD-190-19).

use jiff::civil::Date;
use rd_notify::{NotificationEvent, NotificationLanguage as L, Text};
use rd_plugin_host::{AccountStatus, Claims, LabelPart};

use super::{Notice, account_check_notices, account_failure_notice, premium_end};

fn account() -> rd_core::Account {
    rd_core::Account {
        id: rd_core::AccountId::new(),
        provider: "rapidgator".to_owned(),
        label: "Main".to_owned(),
        username: Some("someone@example.test".to_owned()),
        credential_mode: None,
        proxy_profile_id: None,
        enabled: true,
        has_secret: true,
        has_cookies: false,
        sort_order: 0,
    }
}

fn day(text: &str) -> Date {
    text.parse().expect("date")
}

fn status(valid: bool, label: Vec<LabelPart>) -> AccountStatus {
    AccountStatus {
        valid,
        premium: valid,
        label,
        traffic_left: None,
        traffic_used: None,
    }
}

fn part(code: &str, until: Option<&str>) -> LabelPart {
    LabelPart {
        code: code.to_owned(),
        params: until
            .map(|until| [("until".to_owned(), until.to_owned())].into())
            .unwrap_or_default(),
        message: String::new(),
    }
}

#[test]
fn a_scheduled_backup_is_announced_once_per_run_whichever_way_it_failed() {
    let failed = Notice::backup_failed("run-1", "backup.destination_unreachable", "gone");
    let partial = Notice::backup_partial("run-1", &["NAS: refused".to_owned()]);
    assert_eq!(failed.event, NotificationEvent::BackupFailed);
    assert_eq!(partial.event, NotificationEvent::BackupFailed);
    assert_eq!(failed.key, "backup_failed:run-1");
    assert_eq!(failed.key, partial.key, "one run, one notice");
    assert!(
        failed
            .body
            .say(L::En)
            .contains("backup.destination_unreachable")
    );
    assert!(partial.body.say(L::En).contains("NAS: refused"));
}

#[test]
fn a_failed_verification_is_announced_once_per_verification() {
    let notice = Notice::backup_verify_failed(
        "verify-1",
        "rdownloader-2026.rdbackup",
        "NAS",
        "backup.verify_digest_mismatch",
        "changed",
    );
    assert_eq!(notice.event, NotificationEvent::BackupVerifyFailed);
    assert_eq!(notice.key, "backup_verify_failed:verify-1");
    assert!(notice.body.say(L::En).contains("rdownloader-2026.rdbackup"));
    assert!(
        notice
            .body
            .say(L::En)
            .contains("backup.verify_digest_mismatch")
    );
}

#[test]
fn a_failed_automatic_plugin_update_is_keyed_by_plugin_and_version() {
    let notice =
        Notice::plugin_update_failed("rapidgator", "Rapidgator", "1.3.0", "repository.offline");
    assert_eq!(notice.event, NotificationEvent::PluginUpdateFailed);
    assert_eq!(notice.key, "plugin_update_failed:rapidgator:1.3.0");
    assert_ne!(
        notice.key,
        Notice::plugin_update_available(
            "rapidgator",
            "Rapidgator",
            "1.2.0",
            "1.3.0",
            &Claims::default()
        )
        .key,
        "failing and waiting are two notices"
    );
    assert!(notice.body.say(L::En).contains("repository.offline"));
}

#[test]
fn an_update_is_keyed_by_its_version_and_a_plugin_update_by_plugin_and_version() {
    let update = Notice::update_available("1.9.1", "1.9.0");
    assert_eq!(update.event, NotificationEvent::UpdateAvailable);
    assert_eq!(update.key, "update_available:1.9.1");
    assert_eq!(
        Notice::update_available("1.9.1", "1.8.1").key,
        update.key,
        "the version that checks does not make it a new notice"
    );
    // RD-1240-27: before, after and failed are three notices of one version.
    let installing = Notice::update_installing("1.9.1", "1.9.0");
    assert_eq!(installing.event, NotificationEvent::UpdateAvailable);
    assert_eq!(installing.key, "update_installing:1.9.1");
    let installed = Notice::update_installed("1.9.1", "1.9.0");
    assert_eq!(installed.event, NotificationEvent::UpdateInstalled);
    assert_eq!(installed.key, "update_installed:1.9.1");
    let failed = Notice::update_failed("1.9.1", "1.9.0", "update.health_timeout");
    assert_eq!(failed.event, NotificationEvent::UpdateFailed);
    assert_eq!(failed.key, "update_failed:1.9.1");
    assert!(
        failed.body.say(L::En).contains("update.health_timeout")
            && failed.body.say(L::En).contains("1.9.0")
    );
    let plugin = Notice::plugin_update_available(
        "rapidgator",
        "Rapidgator",
        "1.2.0",
        "1.3.0",
        &Claims::default(),
    );
    assert_eq!(plugin.event, NotificationEvent::PluginUpdateAvailable);
    assert_eq!(plugin.key, "plugin_update_available:rapidgator:1.3.0");
    assert!(plugin.body.say(L::En).contains("1.2.0"));
    // RD-1240-32: once per restart, by the moment it began.
    let restarting =
        Notice::service_restarting("2026-10-10T03:00:00+00:00", "Rapidgator 1.3.0", true);
    assert_eq!(restarting.event, NotificationEvent::ServiceRestarting);
    assert_eq!(
        restarting.key,
        "service_restarting:2026-10-10T03:00:00+00:00"
    );
    assert!(
        restarting.body.say(L::En).contains("Rapidgator 1.3.0")
            && restarting.body.say(L::En).contains("by itself")
    );
}

#[test]
fn a_premium_end_within_a_week_is_announced_once_per_date() {
    let account = account();
    let today = day("2026-10-02");
    let soon = account_check_notices(
        &account,
        &status(
            true,
            vec![part(
                "plugin.account.premium_until",
                Some("2026-10-08 23:59:59"),
            )],
        ),
        today,
    );
    assert_eq!(soon.len(), 1, "{soon:?}");
    assert_eq!(soon[0].event, NotificationEvent::AccountExpiring);
    assert_eq!(
        soon[0].key,
        format!("account_expiring:{}:2026-10-08", account.id)
    );
    assert!(
        soon[0].body.say(L::En).contains("ends on 2026-10-08"),
        "{soon:?}"
    );
    assert!(
        !soon[0].body.say(L::En).contains("someone@example.test"),
        "a notice never names the user name"
    );

    let later = account_check_notices(
        &account,
        &status(
            true,
            vec![part("plugin.account.premium_until", Some("2026-10-20"))],
        ),
        today,
    );
    assert!(later.is_empty(), "{later:?}");
}

#[test]
fn an_ended_premium_is_announced_and_an_unreadable_date_is_not_guessed() {
    let account = account();
    let today = day("2026-10-02");
    let ended = account_check_notices(
        &account,
        &status(true, vec![part("plugin.account.premium_expired", None)]),
        today,
    );
    assert_eq!(ended.len(), 1);
    assert_eq!(
        ended[0].key,
        format!("account_expiring:{}:ended", account.id)
    );
    let past = account_check_notices(
        &account,
        &status(
            true,
            vec![part("plugin.account.premium_until", Some("2026-09-30"))],
        ),
        today,
    );
    assert!(
        past[0].body.say(L::En).contains("ended on 2026-09-30"),
        "{past:?}"
    );

    assert_eq!(premium_end("2027-01-31T00:00:00Z"), Some(day("2027-01-31")));
    assert_eq!(premium_end("31.01.2027"), None);
    assert_eq!(premium_end("soon"), None);
}

#[test]
fn an_invalid_account_is_announced_at_most_once_a_day() {
    let account = account();
    let today = day("2026-10-02");
    let refused = account_check_notices(&account, &status(false, Vec::new()), today);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].event, NotificationEvent::AccountInvalid);
    assert_eq!(
        refused[0].key,
        format!("account_invalid:{}:2026-10-02", account.id)
    );

    let failure = rd_core::Failure::new(rd_core::FailureKind::AccountInvalid, "wrong password");
    let failed = account_failure_notice(&account, &failure, today).expect("a notice");
    assert_eq!(
        failed.key, refused[0].key,
        "one a day, however it was noticed"
    );
    assert!(failed.body.say(L::En).contains("wrong password"));

    let offline = rd_core::Failure::new(
        rd_core::FailureKind::Transient {
            retry_after_seconds: None,
        },
        "timeout",
    );
    assert!(
        account_failure_notice(&account, &offline, today).is_none(),
        "an unreachable provider says nothing about the account"
    );
}

/// RD-1480-11: a notice is said in the language asked for; its codes, its key and what fills a
/// rule's own wording stay the same.
#[test]
fn a_notice_speaks_the_chosen_language() {
    let refused =
        &account_check_notices(&account(), &status(false, Vec::new()), day("2026-10-02"))[0];
    for language in L::ALL {
        let body = refused.body.say(language);
        assert!(body.contains("Main (rapidgator)"), "{language:?}: {body}");
        assert!(
            body.contains(&Text::new("account_invalid.refused").say(language)),
            "{language:?}: {body}"
        );
        assert!(!body.contains('{'), "{language:?}: {body}");
    }
    assert_ne!(refused.body.say(L::De), refused.body.say(L::En));
    assert_eq!(
        refused.values.get(rd_notify::Placeholder::Error),
        "the provider refused the account"
    );
    let failed = Notice::update_failed("1.9.1", "1.9.0", "update.health_timeout");
    for language in L::ALL {
        let body = failed.body.say(language);
        assert!(
            body.contains("update.health_timeout"),
            "{language:?}: {body}"
        );
    }
}

/// RD-1280-02: a notice carries what its event's placeholders name, and the account by its label
/// and provider only -- never the user name a rule's wording could otherwise put in a chat.
#[test]
fn a_notice_carries_its_placeholder_values_and_no_user_name() {
    use rd_notify::Placeholder as P;
    let failed =
        Notice::plugin_update_failed("hoster", "Example Hoster", "2.1.0", "plugin.signature");
    assert_eq!(failed.values.get(P::Plugin), "Example Hoster");
    assert_eq!(failed.values.get(P::Version), "2.1.0");
    assert_eq!(failed.values.get(P::Error), "plugin.signature");
    let verify = Notice::backup_verify_failed("v-1", "a.rdbackup", "NAS", "backup.changed", "hash");
    assert_eq!(verify.values.get(P::StorageTarget), "NAS");
    assert_eq!(verify.values.get(P::Error), "hash");
    assert_eq!(
        Notice::update_installed("1.28.0", "1.27.3")
            .values
            .get(P::Version),
        "1.28.0"
    );

    let invalid = Notice::account_invalid(&account(), "refused", day("2026-10-13"));
    assert_eq!(invalid.values.get(P::Account), "Main (rapidgator)");
    assert_eq!(invalid.values.get(P::Error), "refused");
    let expiring = Notice::account_expiring(&account(), Some(day("2026-10-15")), day("2026-10-13"));
    assert_eq!(expiring.values.get(P::Account), "Main (rapidgator)");
    for notice in [invalid, expiring] {
        for placeholder in P::ALL {
            assert!(
                !notice
                    .values
                    .get(placeholder)
                    .contains("someone@example.test"),
                "{placeholder:?}"
            );
        }
        // Every value a notice carries is one its event fills.
        for placeholder in P::ALL {
            if !notice.values.get(placeholder).is_empty() {
                assert!(
                    notice.event.placeholders().contains(&placeholder),
                    "{placeholder:?}"
                );
            }
        }
    }
}

/// RD-1650-29: what an update claims newly stands in its notice, and in the one of a plugin that
/// came with the program; the key stays the version's.
#[test]
fn a_plugin_that_claims_more_names_it_in_its_notice() {
    let added = Claims {
        links: vec!["*.short.test".to_owned()],
        ..Claims::default()
    };
    let waiting = Notice::plugin_update_available("box", "Box", "1.2.0", "1.3.0", &added);
    assert_eq!(waiting.key, "plugin_update_available:box:1.3.0");
    let bundled = Notice::bundled_plugin_widened(&rd_plugin_host::WidenedPlugin {
        id: rd_core::PluginId::new(),
        name: "Box".to_owned(),
        from: "1.2.0".to_owned(),
        version: "1.3.0".to_owned(),
        added,
    });
    assert_ne!(bundled.key, waiting.key);
    for language in L::ALL {
        for notice in [&waiting, &bundled] {
            let said = notice.body.say(language);
            assert!(
                said.contains("*.short.test") && said.contains("1.2.0") && !said.contains('{'),
                "{language:?}: {said}"
            );
        }
    }
}
