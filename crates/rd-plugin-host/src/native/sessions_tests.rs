//! RD-1730-01: one sign-in for an account's calls, one new one when the provider refused it.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::Duration;

use rd_core::{AccountId, Failure, FailureKind};
use rd_plugin_api::{HostHttpRequest, HostHttpResponse, RequestAuthority};

use super::{
    RENEWALS, RENEWALS_WITHIN, SessionUse, Sessions, SignIn, State, fingerprint, token_in,
};

const AT: &str = "response.token";

fn answer(status: u16, body: &str) -> HostHttpResponse {
    HostHttpResponse {
        status,
        final_url: "https://hoster.test/login".parse().expect("url"),
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }
}

fn call(plugin: &str) -> Arc<SessionUse> {
    SessionUse::new(plugin.to_owned(), "1.0.0".to_owned(), false)
}

/// A hoster that hands out `t1`, `t2`, … and counts the sign-ins.
#[derive(Default)]
struct Hoster {
    sign_ins: AtomicU32,
    refuses: bool,
}

impl Hoster {
    async fn answer(&self) -> Result<HostHttpResponse, Failure> {
        let number = self.sign_ins.fetch_add(1, Ordering::SeqCst) + 1;
        // Every call that starts at the same time gets to wait for this one.
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        Ok(if self.refuses {
            answer(200, r#"{"response":null,"status":400}"#)
        } else {
            answer(200, &format!(r#"{{"response":{{"token":"t{number}"}}}}"#))
        })
    }

    fn count(&self) -> u32 {
        self.sign_ins.load(Ordering::SeqCst)
    }
}

struct Fixture {
    sessions: Sessions,
    hoster: Hoster,
    account: AccountId,
}

impl Fixture {
    fn new(refuses: bool) -> Self {
        Self {
            sessions: Sessions::default(),
            hoster: Hoster {
                refuses,
                ..Hoster::default()
            },
            account: AccountId::new(),
        }
    }

    async fn sign_in(&self, call: &SessionUse, password: u8) -> Option<String> {
        let sign_in = SignIn {
            call,
            account: self.account,
            proxy: None,
            request: [password; 32],
            token_at: AT,
        };
        let answer = self
            .sessions
            .sign_in(sign_in, self.hoster.answer())
            .await
            .expect("answer");
        token_in(&answer, AT)
    }
}

#[tokio::test]
async fn files_one_after_the_other_and_at_once_share_one_sign_in() {
    let fixture = Fixture::new(false);
    let calls: Vec<_> = (0..28).map(|_| call("a")).collect();
    let tokens =
        futures_util::future::join_all(calls.iter().map(|call| fixture.sign_in(call, 1))).await;
    assert!(tokens.iter().all(|token| token.as_deref() == Some("t1")));
    assert_eq!(
        fixture.sign_in(&call("a"), 1).await.as_deref(),
        Some("t1"),
        "a later file"
    );
    assert_eq!(fixture.hoster.count(), 1);
    assert_eq!(calls[3].take_tokens(), ["t1"], "masked in the call's log");
    assert!(calls[3].take_tokens().is_empty());
}

#[tokio::test]
async fn a_refused_session_is_replaced_once_for_all_who_held_it() {
    let fixture = Fixture::new(false);
    let calls: Vec<_> = (0..5).map(|_| call("a")).collect();
    for call in &calls {
        fixture.sign_in(call, 1).await;
    }
    let tokens =
        futures_util::future::join_all(calls.iter().map(|call| fixture.sign_in(call, 1))).await;
    assert!(tokens.iter().all(|token| token.as_deref() == Some("t2")));
    assert_eq!(fixture.hoster.count(), 2);
}

#[tokio::test]
async fn a_provider_that_refuses_every_session_is_not_signed_in_to_per_file() {
    let fixture = Fixture::new(false);
    for _ in 0..28 {
        let file = call("a");
        fixture.sign_in(&file, 1).await.expect("the kept session");
        fixture.sign_in(&file, 1).await.expect("after the refusal");
    }
    let allowed = 1 + u32::try_from(RENEWALS).expect("small");
    assert_eq!(fixture.hoster.count(), allowed);

    fixture.sign_in(&call("a"), 2).await.expect("signed in");
    assert_eq!(
        fixture.hoster.count(),
        allowed + 1,
        "a new password is tried"
    );
}

#[test]
fn renewals_are_allowed_again_after_the_hour() {
    let start = std::time::Instant::now();
    let mut state = State::default();
    assert!((0..RENEWALS).all(|_| state.may_renew(start)));
    assert!(!state.may_renew(start));
    assert!(state.may_renew(start + RENEWALS_WITHIN));
}

#[tokio::test]
async fn files_that_waited_for_a_refused_sign_in_do_not_try_it_again() {
    let fixture = Fixture::new(true);
    let calls: Vec<_> = (0..5).map(|_| call("a")).collect();
    let tokens =
        futures_util::future::join_all(calls.iter().map(|call| fixture.sign_in(call, 1))).await;
    assert!(tokens.iter().all(Option::is_none));
    assert_eq!(fixture.hoster.count(), 1);
    // A refusal is not a session: the next file asks again.
    fixture.sign_in(&call("a"), 1).await;
    assert_eq!(fixture.hoster.count(), 2);
}

#[tokio::test]
async fn a_failed_request_is_shared_and_not_kept() {
    let fixture = Fixture::new(false);
    let call = call("a");
    let sign_in = SignIn {
        call: &call,
        account: fixture.account,
        proxy: None,
        request: [1; 32],
        token_at: AT,
    };
    let failure = fixture
        .sessions
        .sign_in(sign_in, async {
            Err(Failure::coded(
                FailureKind::Transient {
                    retry_after_seconds: None,
                },
                "plugin.http_timeout",
                "timed out",
            ))
        })
        .await
        .expect_err("failure");
    assert_eq!(failure.code.as_deref(), Some("plugin.http_timeout"));
    assert_eq!(fixture.sign_in(&call, 1).await.as_deref(), Some("t1"));
}

#[tokio::test]
async fn another_password_plugin_version_account_or_proxy_gets_no_kept_session() {
    let mut fixture = Fixture::new(false);
    fixture.sign_in(&call("a"), 1).await;
    assert_eq!(fixture.sign_in(&call("b"), 1).await.as_deref(), Some("t2"));
    let newer = SessionUse::new("a".to_owned(), "1.0.1".to_owned(), false);
    assert_eq!(fixture.sign_in(&newer, 1).await.as_deref(), Some("t3"));
    // The old password's session is gone with the new one.
    assert_eq!(fixture.sign_in(&call("a"), 2).await.as_deref(), Some("t4"));
    assert_eq!(fixture.sign_in(&call("a"), 1).await.as_deref(), Some("t5"));
    let proxied = call("a");
    let through_proxy = SignIn {
        call: &proxied,
        account: fixture.account,
        proxy: Some("proxy".to_owned()),
        request: [1; 32],
        token_at: AT,
    };
    fixture
        .sessions
        .sign_in(through_proxy, fixture.hoster.answer())
        .await
        .expect("answer");
    assert_eq!(fixture.hoster.count(), 6);
    fixture.account = AccountId::new();
    assert_eq!(fixture.sign_in(&call("a"), 1).await.as_deref(), Some("t7"));
}

#[tokio::test]
async fn a_check_signs_in_again_once_the_answer_is_old_and_renews_it_for_the_files() {
    let fixture = Fixture::new(false);
    fixture.sign_in(&call("a"), 1).await;
    let check = SessionUse::new("a".to_owned(), "1.0.0".to_owned(), true);
    assert_eq!(fixture.sign_in(&check, 1).await.as_deref(), Some("t1"));

    let old = Arc::new(SessionUse {
        plugin_id: "a".to_owned(),
        plugin_version: "1.0.0".to_owned(),
        max_age: Duration::ZERO,
        given: std::sync::Mutex::default(),
    });
    assert_eq!(fixture.sign_in(&old, 1).await.as_deref(), Some("t2"));
    assert_eq!(fixture.sign_in(&call("a"), 1).await.as_deref(), Some("t2"));
}

#[test]
fn only_a_string_at_exactly_that_place_of_a_successful_answer_is_a_token() {
    let token = |status, body, at| token_in(&answer(status, body), at);
    assert_eq!(
        token(200, r#"{"auth_token":"x"}"#, "auth_token").as_deref(),
        Some("x")
    );
    for (status, body, at) in [
        (401, r#"{"response":{"token":"x"}}"#, AT),
        (200, r#"{"response":{"token":""}}"#, AT),
        (200, r#"{"response":{"token":7}}"#, AT),
        (200, r#"{"response":[{"token":"x"}]}"#, AT),
        (200, r#"{"response":[{"token":"x"}]}"#, "response.0.token"),
        (200, r#"{"token":"x"}"#, AT),
        (200, "<html>", AT),
    ] {
        assert_eq!(token(status, body, at), None, "{status} {body}");
    }
}

#[test]
fn the_fingerprint_tells_credentials_apart_and_does_not_run_parts_together() {
    let request = |user: &str, password: &str| HostHttpRequest {
        method: "POST".to_owned(),
        url: "https://hoster.test/login".parse().expect("url"),
        query: Vec::new(),
        headers: vec![rd_plugin_api::HostRequestValue {
            name: user.to_owned(),
            value_template: password.to_owned(),
        }],
        body: Vec::new(),
        granted_secret: None,
        authority: RequestAuthority::Provider,
        write_methods: false,
    };
    let base = fingerprint(&request("ab", "c"));
    assert_eq!(base, fingerprint(&request("ab", "c")));
    assert_ne!(base, fingerprint(&request("ab", "d")));
    assert_ne!(base, fingerprint(&request("a", "bc")));
}
