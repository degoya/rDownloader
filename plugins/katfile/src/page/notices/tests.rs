use super::*;

const FILE_URL: &str = "https://katfile.com/abc123/name.rar.html";

#[test]
fn premium_text_is_found() {
    for html in [
        "This file is available for Premium",
        "<p>THIS FILE is available\n for <b>premium</b> Users only.</p>",
    ] {
        assert_eq!(
            premium_only_reason(html, FILE_URL),
            Some(PREMIUM_REASON),
            "{html}"
        );
    }
}

#[test]
fn registration_redirect_is_found() {
    for url in [
        "https://katfile.com/?op=registration&redirect=abc123",
        "/?redirect=abc123&OP=Registration#top",
    ] {
        assert_eq!(
            premium_only_reason("", url),
            Some(REGISTRATION_REASON),
            "{url}"
        );
    }
}

#[test]
fn the_page_wins_over_the_redirect() {
    let url = "https://katfile.com/?op=registration&redirect=x";
    assert_eq!(
        premium_only_reason("This file is available for Premium", url),
        Some(PREMIUM_REASON)
    );
}

#[test]
fn other_pages_give_no_reason() {
    for url in [
        "",
        "?",
        FILE_URL,
        "https://katfile.com/op=registration",
        "https://katfile.com/?op=registration_done",
        "https://katfile.com/?redirect=/?op=registration",
        "https://katfile.com/#?op=registration",
        "https://katfile.com/\u{fc}?\u{f6}&",
    ] {
        assert_eq!(
            premium_only_reason("<p>Get Premium</p>", url),
            None,
            "{url}"
        );
    }
    let hidden = "<!-- This file is available for Premium --><p>Free download";
    assert_eq!(premium_only_reason(hidden, FILE_URL), None);
}

#[test]
fn estimated_time_counts_tenths() {
    for (html, expected) in [
        ("<script>var estimated_time = 600;</script>", Some(60)),
        ("var  estimated_time=601;", Some(61)),
        ("var estimated_time = 1", Some(1)),
        ("var estimated_time = 0; var estimated_time = 50;", Some(5)),
        (
            "var estimated_time = 99999999999999999999999999;",
            Some(86_400),
        ),
        ("var estimated_time = 0;", None),
        ("var estimated_time = -600;", None),
        ("var estimated_time = sp\u{e4}ter;", None),
        ("var estimated_time =", None),
        ("var estimated_time", None),
        ("var estimated_time_left = 600;", None),
        ("var my_estimated_time = 600;", None),
        ("if (estimated_time = 600)", None),
        ("", None),
    ] {
        assert_eq!(estimated_wait_seconds(html), expected, "{html}");
    }
}
