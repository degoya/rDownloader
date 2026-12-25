//! RD-1190-22: what a rule hands on is held to the rule. The captcha page goes to the solver and
//! to the person's browser, so it is one of the rule's own hosts; and the package name a page
//! returned is cut to what a package name may be.
//!
//! RD-1670-06: a run stays within its time and its size whatever a page returns.

use std::time::Duration;

use serde_json::json;

use super::{
    Executor, Limits, MAX_ADDRESS_BYTES, MAX_VALUES,
    exec_tests::{from_variable, rule, url},
    fakes::{Dns, Recorded, RecordingBroker, TestClock},
    ports::{FetchResponse, SystemClock},
    steps::MAX_PACKAGE_NAME_CHARS,
};

const START: &str = "https://board.test/release/one";

#[tokio::test]
async fn a_captcha_page_outside_the_rules_hosts_never_reaches_the_solver() {
    let rule = rule(
        json!([
            { "kind": "fetch" },
            { "kind": "captcha", "challenge": "recaptcha-v2", "sitekey": "6Lx-KEY",
              "page": "https://victim.test/signup", "into": "answer" },
            { "kind": "regex", "pattern": "(https://[^ ]+)", "into": "links", "all": true }
        ]),
        from_variable("links"),
    );
    let fetcher = Recorded::new().page(START, "https://a.test/x");
    let broker = RecordingBroker::default();
    let clock = TestClock::new();
    let refused = Executor::new(&fetcher, &Dns::public(), &clock)
        .with_captcha(&broker)
        .run(&rule, &url(START))
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), "site_rules.target_not_allowed");
    assert!(broker.seen.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn a_package_name_is_cut_to_what_the_queue_takes() {
    let rule = rule(
        json!([
            { "kind": "fetch" },
            { "kind": "regex", "pattern": "(https://[^ ]+)", "into": "links", "all": true }
        ]),
        json!({ "from": "title" }),
    );
    let body = format!(
        "<title>{}</title> https://a.test/x",
        "Release ".repeat(MAX_PACKAGE_NAME_CHARS)
    );
    let fetcher = Recorded::new().page(START, &body);
    let clock = TestClock::new();
    let crawl = Executor::new(&fetcher, &Dns::public(), &clock)
        .run(&rule, &url(START))
        .await
        .expect("crawled");
    let name = crawl.package_name.expect("a name");
    assert!(name.chars().count() <= MAX_PACKAGE_NAME_CHARS, "{name}");
    assert!(name.starts_with("Release Release"), "{name}");
    assert!(!name.ends_with(' '), "{name:?}");
}

/// What a rule with these steps answers for `body`, as the refusal's code.
async fn refusal(steps: serde_json::Value, body: &str) -> (&'static str, usize) {
    let rule = rule(steps, from_variable("links"));
    let fetcher = Recorded::new()
        .page(START, body)
        .everything_else(Ok(FetchResponse::ok("https://a.test/x")));
    let clock = TestClock::new();
    let refused = Executor::new(&fetcher, &Dns::public(), &clock)
        .run(&rule, &url(START))
        .await
        .expect_err("refused");
    (refused.code(), fetcher.requests().len())
}

#[tokio::test]
async fn an_address_past_its_size_is_refused_before_it_is_asked() {
    let long = "x".repeat(MAX_ADDRESS_BYTES);
    for next in [
        json!({ "kind": "fetch", "url": "https://board.test/${long}" }),
        json!({ "kind": "form", "url": "https://board.test/${long}", "fields": {} }),
        json!({ "kind": "redirect", "from": "long", "into": "links" }),
    ] {
        // One byte over once anything stands before it.
        let steps = json!([
            { "kind": "fetch" },
            { "kind": "regex", "pattern": "(/x+)", "into": "long" },
            next
        ]);
        assert_eq!(
            refusal(steps, &format!("/{long}")).await,
            ("site_rules.limit_size", 1)
        );
    }
}

#[tokio::test]
async fn the_fields_of_a_form_are_bounded_together() {
    let steps = json!([
        { "kind": "fetch" },
        { "kind": "form", "url": "https://board.test/send",
          "fields": { "a": "${page}", "b": "${page}" } }
    ]);
    let half = Limits::default().max_response_bytes / 2;
    assert_eq!(
        refusal(steps, &"x".repeat(half + 1)).await,
        ("site_rules.limit_size", 1)
    );
}

#[tokio::test]
async fn more_values_than_a_run_may_hold_are_refused() {
    let page = "x".repeat(MAX_VALUES + 1);
    let steps = json!([
        { "kind": "fetch" },
        { "kind": "regex", "pattern": "x", "into": "links", "all": true }
    ]);
    assert_eq!(refusal(steps, &page).await.0, "site_rules.limit_size");

    let list = format!("[0{}]", ",0".repeat(MAX_VALUES));
    let steps = json!([
        { "kind": "fetch-json", "url": START, "path": "", "into": "links" }
    ]);
    assert_eq!(refusal(steps, &list).await.0, "site_rules.limit_size");
}

#[tokio::test]
async fn a_run_holds_a_bounded_amount_of_text() {
    // 31 copies of a page of 4 MiB pass 128 MiB together before the last one.
    let mut steps = vec![json!({ "kind": "fetch" })];
    for copy in 0..31 {
        steps.push(json!({ "kind": "decode", "encoding": "url", "from": "page",
                           "into": format!("copy_{copy}") }));
    }
    let page = "x".repeat(Limits::default().max_response_bytes);
    assert_eq!(
        refusal(serde_json::Value::Array(steps), &page).await.0,
        "site_rules.limit_size"
    );
}

/// The search for every match ends with the run's budget, and the thread that serves everything
/// else is free meanwhile: this runtime has one, and the other task ends first.
#[tokio::test]
async fn a_long_search_ends_with_the_budget_and_blocks_nobody() {
    let rule = rule(
        json!([
            { "kind": "fetch" },
            { "kind": "regex", "pattern": "x*y|x", "into": "links", "all": true }
        ]),
        from_variable("links"),
    );
    let fetcher = Recorded::new().page(START, &"x".repeat(400_000));
    let clock = SystemClock::new();
    let dns = Dns::public();
    let executor = Executor::new(&fetcher, &dns, &clock).with_limits(Limits {
        max_total_time: Duration::from_millis(500),
        ..Limits::default()
    });
    let other = tokio::spawn(tokio::time::sleep(Duration::from_millis(1)));
    let refused = executor.run(&rule, &url(START)).await.expect_err("refused");
    assert_eq!(refused.code(), "site_rules.limit_time");
    assert!(other.is_finished(), "the search held the only thread");
}
