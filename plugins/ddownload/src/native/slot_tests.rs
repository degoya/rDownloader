//! A refused link names the step it was refused at (RD-1600-09). DDownload limits the
//! connections one account may hold; past the limit the link the form made answers `503`. That
//! link is handed out as resolved, so the scheduler keeps it (RD-1610-01); every other refusal
//! says where it came from, so the scheduler can tell it apart from a broken page.

use std::sync::Arc;

use rd_plugin_api::test_support::status_response;
use rd_plugin_api::{Resolver, ResolverHost};
use rd_plugin_types::FailureKind;

use super::super::DdownloadResolver;
use super::{FORM_PAGE, MockHost, SessionHost, html, resolve_request};

const LINK: &str = "https://fs7.ddownload.com/d/r4nd/release.rar";

fn link_page() -> String {
    format!(r#"<a href="https://ddownload.com/premium">Premium</a><a href="{LINK}">Download</a>"#)
}

#[tokio::test]
async fn a_link_refused_for_a_busy_account_is_handed_out_with_one_form() {
    // RD-1610-01: the link is good, the account only has no connection free for it now. The
    // scheduler meets the same `503` and keeps the link; an error would lose it.
    let host = MockHost::in_session(
        vec![
            html(FORM_PAGE),
            html(&link_page()),
            status_response(LINK, 503),
        ],
        false,
    );
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let resolved = resolver
        .resolve(resolve_request())
        .await
        .expect("the link is handed out");

    assert_eq!(resolved.url.as_str(), LINK);
    assert_eq!(resolved.file_name.as_deref(), Some("release.rar"));
    let requests = host.requests.lock().expect("mock lock");
    assert_eq!(requests.len(), 3, "file page, form, probe: {requests:?}");
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1,
        "the form is sent once"
    );
}

#[tokio::test]
async fn a_link_refused_otherwise_names_the_link_as_its_step() {
    let host = MockHost::in_session(
        vec![
            html(FORM_PAGE),
            html(&link_page()),
            status_response(LINK, 500),
        ],
        false,
    );
    let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);

    let failure = resolver
        .resolve(resolve_request())
        .await
        .expect_err("the link was refused");

    assert!(
        matches!(failure.category, FailureKind::Transient { .. }),
        "{failure:?}"
    );
    assert_eq!(failure.code.as_deref(), Some("ddownload.http_error"));
    assert_eq!(
        failure.params.get("status").map(String::as_str),
        Some("500")
    );
    assert_eq!(failure.params.get("step").map(String::as_str), Some("link"));
    assert_eq!(host.requests.lock().expect("mock lock").len(), 3);
}

#[tokio::test]
async fn a_refused_form_and_file_page_name_their_steps() {
    for (responses, step) in [
        (
            vec![status_response(
                "https://ddownload.com/abc123xyz/release.rar",
                503,
            )],
            "file_page",
        ),
        (
            vec![
                html(FORM_PAGE),
                status_response("https://ddownload.com/abc123xyz/release.rar", 502),
            ],
            "form",
        ),
    ] {
        let host = MockHost::in_session(responses, false);
        let resolver = DdownloadResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
        let failure = resolver
            .resolve(resolve_request())
            .await
            .expect_err("refused");
        assert_eq!(failure.params.get("step").map(String::as_str), Some(step));
    }
}
