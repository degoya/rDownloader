//! The audit vocabulary's own rules: every word parses back, and the retention defaults.

use super::{AuditAction, AuditActorKind, AuditOutcome, AuditRetentionSettings};

#[test]
fn every_action_has_a_distinct_word_that_parses_back() {
    let mut seen = std::collections::BTreeSet::new();
    for action in AuditAction::ALL {
        assert!(seen.insert(action.as_str()), "duplicate {action:?}");
        assert_eq!(AuditAction::parse(action.as_str()), Some(action));
    }
    assert_eq!(seen.len(), AuditAction::ALL.len());
    assert_eq!(AuditAction::parse("nothing_like_it"), None);
}

#[test]
fn outcomes_and_actor_kinds_parse_their_own_word_and_nothing_else() {
    for outcome in AuditOutcome::ALL {
        assert_eq!(AuditOutcome::parse(outcome.as_str()), Some(outcome));
    }
    for kind in AuditActorKind::ALL {
        assert_eq!(AuditActorKind::parse(kind.as_str()), Some(kind));
    }
    assert_eq!(AuditOutcome::parse("partial"), None);
    assert_eq!(AuditActorKind::parse("root"), None);
}

#[test]
fn the_named_actions_of_the_job_all_exist() {
    for word in [
        "login_succeeded",
        "login_failed",
        "token_used",
        "token_created",
        "token_revoked",
        "settings_changed",
        "plugin_installed",
        "plugin_key_revoked",
        "download_deleted",
        "package_deleted",
        "category_deleted",
        "storage_root_deleted",
        "backup_restored",
        "logs_cleared",
        "audit_cleared",
        "stats_cleared",
        "notifications_cleared",
        "notifications_discarded",
        "storage_history_cleared",
        "content_index_cleared",
        "history_cleared",
    ] {
        assert!(AuditAction::parse(word).is_some(), "missing {word}");
    }
}

#[test]
fn a_missing_retention_field_reads_as_the_default() {
    let parsed: AuditRetentionSettings =
        serde_json::from_value(serde_json::json!({ "audit_retention_days": 90 })).expect("slice");
    assert_eq!(parsed.audit_retention_days, 90);
    assert_eq!(parsed.audit_retention_records, 100_000);
}
