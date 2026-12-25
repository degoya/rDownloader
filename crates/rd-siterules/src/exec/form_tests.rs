//! A `form` step: to the page just read, and through a redirect (RD-1680-05).

use serde_json::json;

use super::{
    Crawl, Executor, Limits, RunError,
    exec_tests::{from_variable, rule, url},
    fakes::{Dns, Recorded, TestClock},
    ports::{FetchResponse, Method},
};
use crate::format::Rule;

const START: &str = "https://board.test/release/one";
const NEXT: &str = "https://files.board.test/go";
const LINK: &str = "https://a.test/final";

/// Reads the page, submits its token to `target` and takes the links of the answer.
fn submitting(target: &str) -> Rule {
    rule(
        json!([
            { "kind": "fetch" },
            { "kind": "regex", "pattern": "token=([a-z0-9]+)", "into": "token" },
            { "kind": "form", "url": target, "fields": { "t": "${token}" } },
            { "kind": "regex", "pattern": "(https://a[^ ]+)", "into": "links", "all": true }
        ]),
        from_variable("links"),
    )
}

/// The same form twice, each time with the token of the page in hand.
fn submitting_twice() -> Rule {
    rule(
        json!([
            { "kind": "fetch" },
            { "kind": "regex", "pattern": "token=([a-z0-9]+)", "into": "token" },
            { "kind": "form", "url": START, "fields": { "t": "${token}" } },
            { "kind": "regex", "pattern": "token=([a-z0-9]+)", "into": "token" },
            { "kind": "form", "url": START, "fields": { "t": "${token}" } },
            { "kind": "regex", "pattern": "(https://a[^ ]+)", "into": "links", "all": true }
        ]),
        from_variable("links"),
    )
}

fn redirect(status: u16, location: &str) -> FetchResponse {
    FetchResponse {
        status,
        headers: vec![("location".to_owned(), location.to_owned())],
        body: String::new(),
    }
}

async fn run_within(rule: &Rule, fetcher: &Recorded, limits: Limits) -> Result<Crawl, RunError> {
    Executor::new(fetcher, &Dns::public(), &TestClock::new())
        .with_limits(limits)
        .run(rule, &url(START))
        .await
}

async fn run(rule: &Rule, fetcher: &Recorded) -> Result<Crawl, RunError> {
    run_within(rule, fetcher, Limits::default()).await
}

/// Method, address and the field `t` of every request, in order.
fn asked(fetcher: &Recorded) -> Vec<(Method, String, Option<String>)> {
    fetcher
        .requests()
        .into_iter()
        .map(|request| {
            (
                request.method,
                request.url.to_string(),
                request.form.get("t").cloned(),
            )
        })
        .collect()
}

fn got(address: &str) -> (Method, String, Option<String>) {
    (Method::Get, address.to_owned(), None)
}

fn sent(address: &str, token: &str) -> (Method, String, Option<String>) {
    (Method::Post, address.to_owned(), Some(token.to_owned()))
}

#[tokio::test]
async fn a_form_to_the_page_just_read_is_submitted() {
    let fetcher = Recorded::new()
        .page(START, "token=one")
        .posted(START, FetchResponse::ok(LINK));
    let crawl = run(&submitting(START), &fetcher).await.expect("crawled");
    assert_eq!(crawl.links, [LINK]);
    assert_eq!(crawl.pages_fetched, 2);
    assert_eq!(asked(&fetcher), [got(START), sent(START, "one")]);
}

#[tokio::test]
async fn a_form_that_leads_back_to_its_page_reads_the_page_again() {
    let fetcher = Recorded::new()
        .page(START, "token=one https://a.test/final")
        .posted(START, redirect(303, START));
    let crawl = run(&submitting(START), &fetcher).await.expect("crawled");
    assert_eq!(crawl.links, [LINK]);
    assert_eq!(
        asked(&fetcher),
        [got(START), sent(START, "one"), got(START)]
    );
}

#[tokio::test]
async fn a_page_that_answers_a_form_with_the_same_form_ends_as_a_cycle() {
    let fetcher = Recorded::new().page(START, "token=one");
    let refused = run(&submitting_twice(), &fetcher)
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), "site_rules.cycle");
    assert_eq!(asked(&fetcher), [got(START), sent(START, "one")]);
}

#[tokio::test]
async fn a_second_form_with_other_fields_is_submitted_within_the_page_limit() {
    let page = || {
        Recorded::new()
            .page(START, "token=one")
            .posted(START, FetchResponse::ok("token=two https://a.test/final"))
    };
    let fetcher = page();
    run(&submitting_twice(), &fetcher).await.expect("crawled");
    assert_eq!(
        asked(&fetcher),
        [got(START), sent(START, "one"), sent(START, "two")]
    );

    let fetcher = page();
    let limits = Limits {
        max_pages: 2,
        ..Limits::default()
    };
    let refused = run_within(&submitting_twice(), &fetcher, limits)
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), "site_rules.limit_pages");
    assert_eq!(fetcher.requests().len(), 2);
}

#[tokio::test]
async fn a_page_read_twice_is_still_a_cycle() {
    let rule = rule(
        json!([
            { "kind": "fetch" },
            { "kind": "fetch" },
            { "kind": "regex", "pattern": "(https://a[^ ]+)", "into": "links" }
        ]),
        from_variable("links"),
    );
    let fetcher = Recorded::new().page(START, LINK);
    let refused = run(&rule, &fetcher).await.expect_err("refused");
    assert_eq!(refused.code(), "site_rules.cycle");
    assert_eq!(fetcher.requests().len(), 1);
}

#[tokio::test]
async fn a_loop_behind_a_form_ends_as_a_cycle() {
    // The form leads to its page, and the page now leads to itself.
    let steps = json!([
        { "kind": "form", "url": START, "fields": { "t": "one" } },
        { "kind": "regex", "pattern": "(https://a[^ ]+)", "into": "links" }
    ]);
    let rule = rule(steps, from_variable("links"));
    let fetcher = Recorded::new()
        .redirect(START, 302, START)
        .posted(START, redirect(302, START));
    let refused = run(&rule, &fetcher).await.expect_err("refused");
    assert_eq!(refused.code(), "site_rules.cycle");
    assert_eq!(asked(&fetcher), [sent(START, "one"), got(START)]);

    // Two addresses that hand the form to each other.
    let fetcher = Recorded::new()
        .posted(START, redirect(307, NEXT))
        .posted(NEXT, redirect(307, START));
    let refused = run(&rule, &fetcher).await.expect_err("refused");
    assert_eq!(refused.code(), "site_rules.cycle");
    assert_eq!(asked(&fetcher), [sent(START, "one"), sent(NEXT, "one")]);
}

#[tokio::test]
async fn a_307_and_a_308_keep_the_method_and_the_fields() {
    for status in [307, 308] {
        for json in [false, true] {
            let mut rule = submitting("/go");
            if let crate::step::Step::Form { json: as_json, .. } = &mut rule.steps[2] {
                *as_json = json;
            }
            let fetcher = Recorded::new()
                .page(START, "token=one")
                .posted("https://board.test/go", redirect(status, NEXT))
                .posted(NEXT, FetchResponse::ok(LINK));
            let crawl = run(&rule, &fetcher).await.expect("crawled");
            assert_eq!(crawl.links, [LINK]);
            assert_eq!(
                asked(&fetcher),
                [
                    got(START),
                    sent("https://board.test/go", "one"),
                    sent(NEXT, "one")
                ],
                "{status}"
            );
            let last = fetcher.requests().pop().expect("a request");
            assert_eq!(last.json, json, "{status}");
            assert!(!last.addresses.is_empty(), "the hop is resolved and pinned");
        }
    }
}

#[tokio::test]
async fn a_301_302_and_303_ask_the_target_with_a_get_and_no_fields() {
    for status in [301, 302, 303] {
        let fetcher = Recorded::new()
            .page(START, "token=one")
            .posted("https://board.test/go", redirect(status, NEXT))
            .page(NEXT, LINK);
        run(&submitting("/go"), &fetcher).await.expect("crawled");
        assert_eq!(
            asked(&fetcher),
            [got(START), sent("https://board.test/go", "one"), got(NEXT)],
            "{status}"
        );
        let last = fetcher.requests().pop().expect("a request");
        assert!(last.form.is_empty() && !last.json, "{status}");
    }
}

#[tokio::test]
async fn a_form_is_sent_on_only_where_the_rule_may_send_it() {
    for (target, code) in [
        ("https://other.test/go", "site_rules.target_not_allowed"),
        ("http://board.test/go", "site_rules.target_not_allowed"),
        ("https://lan.board.test/go", "site_rules.address_not_public"),
    ] {
        for status in [307, 308] {
            let fetcher = Recorded::new()
                .page(START, "token=one")
                .posted(START, redirect(status, target))
                .everything_else(Ok(FetchResponse::ok(LINK)));
            let refused = Executor::new(
                &fetcher,
                &Dns::public().pointing("lan.board.test", &["192.168.1.1"]),
                &TestClock::new(),
            )
            .run(&submitting(START), &url(START))
            .await
            .expect_err("refused");
            assert_eq!(refused.code(), code, "{status} {target}");
            assert_eq!(
                asked(&fetcher),
                [got(START), sent(START, "one")],
                "{status} {target}"
            );
        }
    }
}

#[tokio::test]
async fn a_form_handed_on_and_on_ends_at_the_depth_limit() {
    let fetcher = Recorded::new()
        .page(START, "token=one")
        .posted("https://board.test/go", redirect(307, "/2"))
        .posted("https://board.test/2", redirect(308, "/3"))
        .posted("https://board.test/3", FetchResponse::ok(LINK));
    let limits = Limits {
        max_depth: 3,
        ..Limits::default()
    };
    let refused = run_within(&submitting("/go"), &fetcher, limits)
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), "site_rules.limit_depth");
    assert_eq!(fetcher.requests().len(), 3);
}
