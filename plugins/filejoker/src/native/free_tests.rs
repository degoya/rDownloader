//! Account-less (free) resolve coverage for the XFS two-form flow.
//!
//! Mirrors `mcrapet/plowshare-modules-legacy`'s `filejoker.sh` step by step (there is no other
//! reference for FileJoker — see `crate::page`'s module doc): file page -> first form posted in
//! free mode -> captcha solved and countdown waited out -> second form posted -> direct link. Each
//! test drives the real resolver against queued mock responses and asserts what the plugin *did*
//! (which requests, which captcha, which wait), not just what it returned.

use rd_plugin_api::test_support::body_of;
use rd_plugin_api::{CaptchaChallenge, ClientIdentity, ResolveRequest, Resolver};
use rd_plugin_types::FailureKind;

use super::super::FilejokerResolver;
use super::{MockHost, SessionHost, file, html};

/// The account-less request the free flow answers.
fn free_request() -> ResolveRequest {
    free_request_for("https://filejoker.net/abc123xyz/release.rar")
}

fn free_request_for(link: &str) -> ResolveRequest {
    ResolveRequest {
        url: link.parse().expect("URL"),
        client: ClientIdentity {
            account_id: None,
            proxy_profile_id: None,
            tls_revision: 0,
        },
    }
}

/// The file page's first-step form — plowshare's `F22`, with the fields it reads off it.
const DOWNLOAD1_PAGE: &str = r#"<form name="F22" method="POST" action="">
<input type="hidden" name="op" value="download1">
<input type="hidden" name="usr_login" value="">
<input type="hidden" name="id" value="abc123xyz">
<input type="hidden" name="fname" value="release.rar">
<input type="hidden" name="referer" value="">
<input type="hidden" name="method_free" value="Free Download">
<input type="hidden" name="method_premium" value="">
</form>"#;

/// The answer to the first form — plowshare's `F1`, plus the countdown and a captcha.
const DOWNLOAD2_PAGE: &str = r#"<form name="F1" method="POST" action="">
<input type="hidden" name="op" value="download2">
<input type="hidden" name="id" value="abc123xyz">
<input type="hidden" name="rand" value="r4nd">
<input type="hidden" name="referer" value="">
<input type="hidden" name="method_free" value="Free Download">
<input type="hidden" name="method_premium" value="">
<input type="hidden" name="down_direct" value="1">
<div class="g-recaptcha" data-sitekey="6Lc-free-key"></div>
</form>
<p>Please Wait <b>30</b> seconds</p>"#;

/// The final page carrying the direct link.
const LINK_PAGE: &str =
    r#"<a href="https://fs1.filejoker.net/d/tok3n/release.rar">Download File</a>"#;

#[tokio::test]
async fn the_free_flow_solves_the_captcha_waits_and_posts_both_forms() {
    let host = MockHost::free(
        vec![
            html(DOWNLOAD1_PAGE),
            html(DOWNLOAD2_PAGE),
            html(LINK_PAGE),
            file("https://fs1.filejoker.net/d/tok3n/release.rar"),
        ],
        Some("captcha-token"),
    );
    let resolver = FilejokerResolver::new(host.clone());

    let resolved = resolver
        .resolve(free_request())
        .await
        .expect("free download resolves");

    assert_eq!(
        resolved.url.as_str(),
        "https://fs1.filejoker.net/d/tok3n/release.rar"
    );
    assert_eq!(resolved.file_name.as_deref(), Some("release.rar"));
    // The transfer must carry the referer, or the hoster refuses the direct link.
    assert_eq!(
        resolved
            .headers
            .iter()
            .find(|header| header.name == "Referer")
            .map(|header| header.value.as_str()),
        Some("https://filejoker.net/")
    );

    // FileJoker's only credential is a cookie session; the free path must never ask for one.
    assert!(
        !*host.cookies_asked.lock().expect("lock"),
        "the free flow must resolve without a cookie session"
    );

    let requests = host.requests.lock().expect("lock");
    assert_eq!(requests.len(), 4, "page, download1, download2, transfer");
    // The first form is posted in free mode: the free marker survives, premium is gone.
    let step_one = body_of(&requests[1]);
    assert_eq!(requests[1].method, "POST");
    assert!(step_one.contains("op=download1"), "{step_one}");
    assert!(step_one.contains("method_free=Free+Download"), "{step_one}");
    assert!(!step_one.contains("method_premium"), "{step_one}");
    assert!(step_one.contains("usr_login="), "{step_one}");
    // The second form carries the captcha token.
    let step_two = body_of(&requests[2]);
    assert!(step_two.contains("op=download2"), "{step_two}");
    assert!(step_two.contains("method_free=Free+Download"), "{step_two}");
    assert!(!step_two.contains("method_premium"), "{step_two}");
    assert!(
        step_two.contains("g-recaptcha-response=captcha-token"),
        "{step_two}"
    );

    // The countdown was waited out, and the captcha was solved before it, so the token is as
    // fresh as possible when the form is posted.
    assert_eq!(*host.waits.lock().expect("lock"), vec![30]);
    let captchas = host.captchas.lock().expect("lock");
    assert_eq!(captchas.len(), 1);
    match &captchas[0] {
        CaptchaChallenge::RecaptchaV2(widget) => {
            assert_eq!(widget.site_key, "6Lc-free-key");
            assert!(widget.page_url.starts_with("https://filejoker.net/"));
        }
        other => panic!("expected a reCAPTCHA v2 challenge, got {other:?}"),
    }
}

/// A hoster that serves the file straight from the page needs neither form nor captcha.
#[tokio::test]
async fn a_hotlink_short_circuits_the_whole_flow() {
    let host = MockHost::free(
        vec![file("https://fs1.filejoker.net/d/tok3n/release.rar")],
        Some("unused"),
    );
    let resolver = FilejokerResolver::new(host.clone());

    let resolved = resolver.resolve(free_request()).await.expect("hotlink");

    assert_eq!(
        resolved.url.as_str(),
        "https://fs1.filejoker.net/d/tok3n/release.rar"
    );
    assert_eq!(host.requests.lock().expect("lock").len(), 1);
    assert!(host.captchas.lock().expect("lock").is_empty());
    assert!(host.waits.lock().expect("lock").is_empty());
}

/// An IP limit must be reported as `IpBlocked` with the stated wait, so the scheduler holds back
/// the hoster's other free links instead of burning a captcha on each of them.
#[tokio::test]
async fn a_stated_ip_limit_becomes_an_ip_block_without_solving_anything() {
    let host = MockHost::free(
        vec![html(
            "<div class=\"err\">Please wait 45 minutes, 30 seconds until the next download</div>",
        )],
        Some("unused"),
    );
    let resolver = FilejokerResolver::new(host.clone());

    let failure = resolver
        .resolve(free_request())
        .await
        .expect_err("an IP limit must fail");

    assert_eq!(
        failure.category,
        FailureKind::IpBlocked {
            retry_after_seconds: Some(45 * 60 + 30)
        }
    );
    assert_eq!(
        failure.code.as_deref(),
        Some("filejoker.free_limit_reached")
    );
    assert_eq!(
        failure.params.get("wait_seconds").map(String::as_str),
        Some("2730")
    );
    assert!(
        host.captchas.lock().expect("lock").is_empty(),
        "no captcha may be spent on a link that is blocked anyway"
    );
}

/// A limit without a stated duration still blocks the hoster; the delay is the scheduler's.
#[tokio::test]
async fn a_limit_without_a_duration_still_blocks_the_hoster() {
    let host = MockHost::free(
        vec![html("<p>Please wait until the next download</p>")],
        Some("unused"),
    );
    let resolver = FilejokerResolver::new(host);

    let failure = resolver
        .resolve(free_request())
        .await
        .expect_err("an IP limit must fail");

    assert_eq!(
        failure.category,
        FailureKind::IpBlocked {
            retry_after_seconds: None
        }
    );
    assert_eq!(
        failure.code.as_deref(),
        Some("filejoker.free_limit_reached")
    );
}

/// Without a solver the flow must report the captcha, not post the form regardless.
#[tokio::test]
async fn a_captcha_without_a_solver_is_reported_verbatim() {
    let host = MockHost::free(vec![html(DOWNLOAD1_PAGE), html(DOWNLOAD2_PAGE)], None);
    let resolver = FilejokerResolver::new(host.clone());

    let failure = resolver
        .resolve(free_request())
        .await
        .expect_err("no solver configured");

    assert_eq!(failure.category, FailureKind::NeedsCaptcha);
    assert_eq!(failure.code.as_deref(), Some("captcha.no_solver"));
    assert_eq!(
        host.requests.lock().expect("lock").len(),
        2,
        "the second form must not be posted without a captcha answer"
    );
}

/// A rejected captcha is retried once with a fresh challenge.
#[tokio::test]
async fn a_rejected_captcha_is_retried_once_then_reported() {
    let rejected = format!("<div class=\"err\">Wrong Captcha</div>{DOWNLOAD2_PAGE}");
    let host = MockHost::free(
        vec![
            html(DOWNLOAD1_PAGE),
            html(DOWNLOAD2_PAGE),
            html(&rejected),
            html(&rejected),
        ],
        Some("captcha-token"),
    );
    let resolver = FilejokerResolver::new(host.clone());

    let failure = resolver
        .resolve(free_request())
        .await
        .expect_err("a twice-rejected captcha fails");

    assert_eq!(failure.category, FailureKind::CaptchaFailed);
    assert_eq!(failure.code.as_deref(), Some("filejoker.captcha_rejected"));
    assert_eq!(
        host.captchas.lock().expect("lock").len(),
        2,
        "the retry must fetch a fresh challenge"
    );
}

/// A page with no usable form is a plugin/site mismatch, not something to retry forever.
#[tokio::test]
async fn a_page_without_a_form_reports_a_diagnosis() {
    let host = MockHost::free(vec![html("<title>Something else</title>")], Some("unused"));
    let resolver = FilejokerResolver::new(host);

    let failure = resolver
        .resolve(free_request())
        .await
        .expect_err("no form to post");

    assert_eq!(failure.category, FailureKind::Permanent);
    assert_eq!(failure.code.as_deref(), Some("filejoker.no_free_form"));
    assert!(
        failure.params.contains_key("diagnosis"),
        "the page's own wording must reach the user"
    );
}

/// FileJoker's free tier refuses large files outright: no wait or captcha can get past it.
#[tokio::test]
async fn the_free_size_limit_is_reported_without_solving_anything() {
    let host = MockHost::free(
        vec![html(
            "<div class=\"err\">Free user can't download large files</div>",
        )],
        Some("unused"),
    );
    let resolver = FilejokerResolver::new(host.clone());

    let failure = resolver
        .resolve(free_request())
        .await
        .expect_err("the free size limit must fail");

    assert_eq!(failure.category, FailureKind::AuthRequired);
    assert_eq!(failure.code.as_deref(), Some("filejoker.free_size_limit"));
    assert!(host.captchas.lock().expect("lock").is_empty());
}

/// The free path must be reachable without any account at all — the whole point of the
/// `requires_account = false` metadata the host dispatches on.
#[test]
fn the_resolver_no_longer_requires_an_account() {
    let resolver = FilejokerResolver::new(MockHost::without_cookies());
    assert!(!resolver.metadata().requires_account);
}

/// GH #56 (RD-1580-24): a `/file/<code>` link runs the free flow too, and its page is fetched as
/// given; without a name in the link the code stands in for it until the transfer names the file.
#[tokio::test]
async fn a_file_form_link_runs_the_free_flow_unchanged() {
    let host = MockHost::free(
        vec![
            html(DOWNLOAD1_PAGE),
            html(DOWNLOAD2_PAGE),
            html(LINK_PAGE),
            file("https://fs1.filejoker.net/d/tok3n/release.rar"),
        ],
        Some("captcha-token"),
    );
    let resolver = FilejokerResolver::new(host.clone());

    let resolved = resolver
        .resolve(free_request_for("https://filejoker.net/file/abc123xyz"))
        .await
        .expect("free download resolves");

    assert_eq!(
        resolved.url.as_str(),
        "https://fs1.filejoker.net/d/tok3n/release.rar"
    );
    let requests = host.requests.lock().expect("lock");
    assert_eq!(requests.len(), 4, "page, download1, download2, transfer");
    assert_eq!(
        requests[0].url.as_str(),
        "https://filejoker.net/file/abc123xyz"
    );
    assert!(body_of(&requests[1]).contains("id=abc123xyz"));
}
