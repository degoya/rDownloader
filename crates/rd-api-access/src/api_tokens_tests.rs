//! The minting rules of `api_tokens.rs`: which scope strings a request may name, and the
//! expiry a token may be given.

use super::{MAX_CALLS_PER_MINUTE, MAX_EXPIRY_DAYS, call_limit, expiry, requested_scopes};
use crate::dto::ApiTokenRequest;

fn request(scopes: &[&str]) -> ApiTokenRequest {
    ApiTokenRequest {
        label: "test".to_owned(),
        scopes: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        expires_in_days: None,
        calls_per_minute: None,
        password: None,
    }
}

#[test]
fn a_named_set_is_granted_exactly() {
    let scopes =
        requested_scopes(&request(&["api:queue", "api:intake"])).expect("both are real areas");
    assert_eq!(
        scopes,
        vec!["api:intake".to_owned(), "api:queue".to_owned()]
    );
}

/// The property the whole model rests on: minting never hands out more than was asked
/// for. `api:queue` implies reading at *check* time, which is not the same as storing a
/// second scope — storing it would make the token look broader than it is in the list.
#[test]
fn minting_never_widens_a_request() {
    for area in [
        "api:read",
        "api:intake",
        "api:queue",
        "api:config",
        "api:secrets",
        "api:admin",
    ] {
        let scopes = requested_scopes(&request(&[area])).expect("a real area");
        assert_eq!(scopes, vec![area.to_owned()], "{area} was widened");
    }
}

/// The capture surface and the API are isolated in both directions, and a minting call is
/// exactly where somebody would try to bridge them.
#[test]
fn the_capture_scope_cannot_be_minted_as_an_api_token() {
    // Nor the tray's queue control (RD-1100-06) or server update (RD-1240-25): they are chosen
    // when an agent is paired.
    for scope in ["capture:*", "capture:queue", "capture:server_update"] {
        let error = requested_scopes(&request(&[scope])).expect_err("capture is not an API area");
        assert_eq!(error.code(), "api.scope_unknown", "{scope}");
    }
}

/// Dropping it would produce a token weaker than the caller believes, which then fails
/// somewhere else entirely, long after the cause.
#[test]
fn an_unknown_scope_is_refused_rather_than_ignored() {
    for name in ["api:everything", "", "read", "api:Read"] {
        assert!(
            requested_scopes(&request(&[name])).is_err(),
            "`{name}` was accepted"
        );
    }
}

/// Re-scoping an existing token goes through the same resolver as minting a new one, so
/// the refusals cannot be softer on the path that *widens* a credential than on the path
/// that creates one.
#[test]
fn re_scoping_resolves_by_exactly_the_same_rules_as_minting() {
    for named in [
        vec!["api:queue".to_owned(), "api:intake".to_owned()],
        vec!["api:*".to_owned()],
        vec!["api:read".to_owned(), "api:read".to_owned()],
    ] {
        assert_eq!(
            super::resolve_scopes(&named).expect("real areas"),
            requested_scopes(&ApiTokenRequest {
                label: "test".to_owned(),
                scopes: named.clone(),
                expires_in_days: None,
                calls_per_minute: None,
                password: None,
            })
            .expect("real areas"),
            "{named:?}"
        );
    }
    for refused in [vec!["capture:*".to_owned()], vec!["api:nope".to_owned()]] {
        assert_eq!(
            super::resolve_scopes(&refused)
                .expect_err("not an API area")
                .code(),
            "api.scope_unknown",
            "{refused:?}"
        );
    }
}

#[test]
fn duplicates_collapse_rather_than_being_stored_twice() {
    let scopes =
        requested_scopes(&request(&["api:read", "api:read", " api:read "])).expect("a real area");
    assert_eq!(scopes, vec!["api:read".to_owned()]);
}

/// Naming no area is least privilege, never everything.
#[test]
fn a_request_naming_no_area_gets_read_access() {
    assert_eq!(
        requested_scopes(&request(&[])).expect("read default"),
        vec![rd_core::API_READ_SCOPE.to_owned()]
    );
}

/// The preview a person chooses against must come from the table that will refuse them,
/// and must order the areas the way the model does.
#[test]
fn the_capability_preview_is_ordered_and_non_trivial() {
    let mut previous = 0;
    for scope in rd_core::Scope::API {
        let reachable = crate::scope_policy::operations_reachable_by(*scope);
        assert!(reachable > 0, "{scope:?} reaches nothing at all");
        if *scope == rd_core::Scope::Metrics {
            // The island (RD-110-01): one route, and nothing of the ladder.
            assert_eq!(
                reachable, 1,
                "api:metrics must reach exactly the exposition"
            );
            continue;
        }
        if *scope != rd_core::Scope::Secrets {
            // Everything that acts also reads, so each area reaches strictly more than
            // reading alone. Secrets is the deliberate exception: it confers nothing.
            assert!(
                reachable > previous || *scope == rd_core::Scope::Read,
                "{scope:?} reaches no more than the area before it"
            );
        }
        if *scope == rd_core::Scope::Read {
            previous = reachable;
        }
    }
}

/// No expiry is the default and stays one (RD-1110-07); a chosen one lands that many days
/// ahead, and a value outside 1 to 3650 days is refused rather than clamped.
#[test]
fn an_expiry_is_optional_and_bounded() {
    assert_eq!(expiry(None).expect("never expires"), None);
    let before = rd_core::Timestamp::now();
    let at = expiry(Some(30)).expect("thirty days").expect("an expiry");
    let ahead = at - before;
    assert!(
        ahead >= rd_core::SignedDuration::from_hours(24 * 30),
        "{ahead}"
    );
    assert!(
        ahead
            < rd_core::SignedDuration::from_hours(24 * 30) + rd_core::SignedDuration::from_mins(1),
        "{ahead}"
    );
    expiry(Some(MAX_EXPIRY_DAYS)).expect("the longest expiry");
    for refused in [0, MAX_EXPIRY_DAYS + 1, u32::MAX] {
        let error = expiry(Some(refused)).expect_err("out of range");
        assert_eq!(error.code(), "api.token_expiry_range", "{refused}");
    }
}

#[test]
fn a_call_limit_is_optional_and_bounded() {
    assert_eq!(call_limit(None).expect("no limit"), None);
    assert_eq!(call_limit(Some(1)).expect("lowest"), Some(1));
    assert_eq!(
        call_limit(Some(MAX_CALLS_PER_MINUTE)).expect("highest"),
        Some(MAX_CALLS_PER_MINUTE)
    );
    for refused in [0, MAX_CALLS_PER_MINUTE + 1] {
        let error = call_limit(Some(refused)).expect_err("out of range");
        assert_eq!(error.code(), "api.token_rate_range", "{refused}");
    }
}

/// The successor's ceiling (RD-1560-02): no limit and no expiry are the loosest values, so a
/// limited or expiring issuer refuses both; equal or tighter passes; no issuer limits nothing.
#[test]
fn a_successor_is_held_to_the_issuers_limits() {
    use super::ceiling::{IssuerLimits, within_issuer};
    let tomorrow = rd_core::Timestamp::now() + rd_core::SignedDuration::from_hours(24);
    let issuer = IssuerLimits {
        calls_per_minute: Some(30),
        expires_at: Some(tomorrow),
    };
    within_issuer(None, None, None).expect("a session limits nothing");
    within_issuer(Some(&issuer), Some(30), Some(tomorrow)).expect("equal is allowed");
    for (calls, code) in [
        (None, "api.token_rate_exceeds_grant"),
        (Some(31), "api.token_rate_exceeds_grant"),
    ] {
        let error = within_issuer(Some(&issuer), calls, Some(tomorrow)).expect_err("looser");
        assert_eq!(error.code(), code, "{calls:?}");
    }
    let later = expiry(Some(2)).expect("two days");
    for expires_at in [None, later] {
        let error = within_issuer(Some(&issuer), Some(10), expires_at).expect_err("later");
        assert_eq!(
            error.code(),
            "api.token_expiry_exceeds_grant",
            "{expires_at:?}"
        );
    }
    let unlimited = IssuerLimits {
        calls_per_minute: None,
        expires_at: None,
    };
    within_issuer(Some(&unlimited), None, None).expect("an unlimited issuer hands on no limit");
}

#[test]
fn loosening_is_lifting_or_raising_a_limit() {
    use super::ceiling::loosens;
    assert!(loosens(Some(10), None));
    assert!(loosens(Some(10), Some(11)));
    assert!(!loosens(Some(10), Some(10)));
    assert!(!loosens(Some(10), Some(5)));
    assert!(!loosens(None, Some(5)));
    assert!(!loosens(None, None));
}
