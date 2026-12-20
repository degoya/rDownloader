//! The premium form goes out once per resolution unless the answer shows it could not have made
//! a link (RD-1591-02). A hoster that counts traffic per link it makes counted a whole file for
//! every second form, and an answer page this plugin did not know was reported as a lapsed
//! session, `no_premium_file`, which blocked the account's files.

use std::sync::Arc;

use rd_plugin_api::{Resolver, ResolverHost};
use rd_plugin_types::FailureKind;

use super::super::DdownloadResolver;
use super::{FORM_PAGE, MockHost, SessionHost, file, html, resolve_request};

/// What came back to the form from a session the site still knows: the sign-out link, no file,
/// no link, no quota message — a page this version does not know.
const SIGNED_IN_ANSWER: &str = r#"<html><head><title>Ultra plan</title></head>
<body><a href="/?op=logout">Log out</a><p>Something new happened.</p></body></html>"#;

/// The same answer for a visitor the site has forgotten: the guest header's login link.
const GUEST_ANSWER: &str = r#"<html><head><title>Download</title></head>
<body><a href="/login">Login</a></body></html>"#;

/// The login page and the sign-in answer, as `login_tests` uses them.
const LOGIN_PAGE: &str = r#"<form method="POST" action="https://ddownload.com/" name="FL">
<input type="hidden" name="op" value="login">
<input type="hidden" name="token" value="09509f485f267c36c2b54fa96330c2b3">
<input type="text" name="login" value="" required>
<input type="password" name="password" required>
</form>"#;
const SIGNED_IN_PAGE: &str = r#"<html><body><a href="/?op=logout">Log out</a></body></html>"#;

fn forms_sent(host: &MockHost) -> usize {
    host.requests
        .lock()
        .expect("mock lock")
        .iter()
        .filter(|request| String::from_utf8_lossy(&request.body).contains("op=download2"))
        .count()
}

#[tokio::test]
async fn a_login_account_sends_the_form_once_when_the_site_still_knows_the_session() {
    let host = MockHost::signing_in(vec![html(FORM_PAGE), html(SIGNED_IN_ANSWER)]);
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let failure = resolver
        .resolve(resolve_request())
        .await
        .expect_err("no file came back");

    assert_eq!(forms_sent(&host), 1, "one form, no sign-in, no second form");
    assert_eq!(host.requests.lock().expect("mock lock").len(), 2);
    assert_eq!(failure.category, FailureKind::Unsupported);
    assert_eq!(
        failure.code.as_deref(),
        Some("ddownload.premium_page_unrecognized")
    );
    assert_eq!(
        failure.params.get("diagnosis").map(String::as_str),
        Some("page \"Ultra plan\" contains no premium link")
    );
}

#[tokio::test]
async fn a_login_account_signs_in_and_sends_the_form_again_after_a_guest_answer() {
    let host = MockHost::signing_in(vec![
        html(FORM_PAGE),
        html(GUEST_ANSWER),
        html(LOGIN_PAGE),
        html(SIGNED_IN_PAGE),
        html(FORM_PAGE),
        file("https://fs7.ddownload.com/d/r4nd/release.rar"),
    ]);
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let resolved = resolver.resolve(resolve_request()).await.expect("resolved");

    assert_eq!(
        resolved.url.as_str(),
        "https://fs7.ddownload.com/d/r4nd/release.rar"
    );
    assert_eq!(
        forms_sent(&host),
        2,
        "a guest's form makes no premium link, so the second one is the first that counts"
    );
}

#[tokio::test]
async fn a_guest_answer_after_the_second_form_is_still_the_session() {
    let host = MockHost::signing_in(vec![
        html(FORM_PAGE),
        html(GUEST_ANSWER),
        html(LOGIN_PAGE),
        html(SIGNED_IN_PAGE),
        html(FORM_PAGE),
        html(GUEST_ANSWER),
    ]);
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let failure = resolver
        .resolve(resolve_request())
        .await
        .expect_err("still a guest");

    assert_eq!(forms_sent(&host), 2);
    assert_eq!(failure.category, FailureKind::AccountInvalid);
    assert_eq!(failure.code.as_deref(), Some("ddownload.no_premium_file"));
}

#[tokio::test]
async fn a_cookie_account_reports_an_unknown_answer_under_its_own_code() {
    let host = MockHost::in_session(vec![html(FORM_PAGE), html(SIGNED_IN_ANSWER)], false);
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let failure = resolver
        .resolve(resolve_request())
        .await
        .expect_err("no file came back");

    assert_eq!(forms_sent(&host), 1);
    assert_eq!(failure.category, FailureKind::Unsupported);
    assert_eq!(
        failure.code.as_deref(),
        Some("ddownload.premium_page_unrecognized")
    );
}

#[tokio::test]
async fn a_quota_page_in_other_words_is_still_the_quota() {
    let host = MockHost::signing_in(vec![
        html(FORM_PAGE),
        html(
            r#"<html><a href="/?op=logout">Log out</a>
<div class="alert">You have reached your daily traffic limit of 200 GB.</div></html>"#,
        ),
    ]);
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let failure = resolver
        .resolve(resolve_request())
        .await
        .expect_err("quota");

    assert_eq!(
        forms_sent(&host),
        1,
        "a used-up quota is never signed in again"
    );
    assert_eq!(failure.code.as_deref(), Some("ddownload.traffic_exhausted"));
    assert_eq!(
        failure.params.get("limit").map(String::as_str),
        Some("of 200 GB")
    );
}
