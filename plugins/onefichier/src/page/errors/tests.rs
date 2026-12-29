use super::PageError::{AccountRequired, IpBlocked, NoFreeSlots, Offline, ServerError, TooFast};
use super::PageStep::{Answer, FilePage};
use super::*;

const HEAD: &str = "<html><head><title>1fichier.com: Cloud Storage</title>\
    <link rel=\"icon\" href=\"https://img.1fichier.com/favicon.ico\" /></head><body>";

/// The recorded download page, with a file name of our own.
fn file_page(name: &str, extra: &str) -> String {
    format!(
        "{HEAD}\n<div class=\"tier-body\"><span class=\"tier-name\">{name}</span>\n\
         <span class=\"tier-feat\">405.44 MB</span></div>{extra}\n\
         <form method=\"POST\" action=\"\"><input type=\"checkbox\" name=\"dl_no_ssl\" /></form></body></html>"
    )
}

/// A page that means the same in both steps.
fn page_error(html: &str) -> Option<PageError> {
    let first = super::page_error(html, FilePage);
    assert_eq!(super::page_error(html, Answer), first, "{html}");
    first
}

fn message(text: &str) -> Option<PageError> {
    page_error(&format!("{HEAD}<div>{text}</div></body></html>"))
}

#[test]
fn every_known_text_has_its_consequence() {
    let wait = IpBlocked(PAUSE);
    for (text, expected) in [
        (
            "all free guest slots are currently in use",
            Some(NoFreeSlots),
        ),
        ("can't connect db", Some(ServerError(PAUSE))),
        ("click here to download", None),
        ("file not found", Some(Offline)),
        (
            "free download is temporarily limited due to high demand",
            Some(NoFreeSlots),
        ),
        (
            "free slots are still available for registered users",
            Some(NoFreeSlots),
        ),
        (
            "has reserved access to the subscribers",
            Some(AccountRequired),
        ),
        ("ip locked", Some(IpBlocked(LOCK))),
        (
            "not possible to free unregistered users",
            Some(AccountRequired),
        ),
        ("our services are in maintenance", Some(ServerError(PAUSE))),
        (
            "please wait a few seconds before downloading new ones",
            Some(TooFast),
        ),
        ("software error", Some(ServerError(PAUSE))),
        ("the free offer is intended to", Some(wait)),
        ("will be unlocked within 1h", Some(IpBlocked(3600))),
        (
            "without premium status, you can download only one file at a time",
            Some(wait),
        ),
        (
            "without premium, you can only download one file at a time",
            Some(wait),
        ),
        (
            "without premium, you must wait between downloads",
            Some(wait),
        ),
        (
            "without subscription, you can only download one file at",
            Some(wait),
        ),
        ("you already downloading", Some(wait)),
        ("you can download only one file at a time", Some(wait)),
        ("you must wait", Some(wait)),
        ("you must wait for another download", Some(wait)),
        ("your requests are too fast", Some(TooFast)),
    ] {
        assert_eq!(message(text), expected, "{text}");
        assert_eq!(
            message(&text.to_uppercase()),
            expected,
            "{text} in capitals"
        );
        assert_eq!(page_error(text), expected, "{text} without markup");
    }
}

#[test]
fn the_recorded_pages() {
    let name = "outlander.s08e01.german.bdrip.x264-intention.rar";
    assert_eq!(page_error(&file_page(name, "")), None);
    let bare_form =
        file_page(name, "").replace("<input type=\"checkbox\" name=\"dl_no_ssl\" />", "");
    assert_eq!(page_error(&bare_form), None);
    let busy = "<div>High demand: all free guest slots are currently in use.</div>\n\
        <a href=\"/login.pl\">Sign in and download now</a>";
    assert_eq!(
        page_error(&format!("{HEAD}{busy}</body></html>")),
        Some(NoFreeSlots)
    );
}

#[test]
fn file_names_are_no_messages() {
    for name in [
        "file not found.rar",
        "software error.zip",
        "You must wait 5 minutes.mkv",
        "IP locked (Gr\u{f6}\u{df}e &amp; \u{dc}bung).7z",
        "click here to download.exe",
    ] {
        let repeated = format!("<p>Your file: {name}</p><title>{name}</title><img alt=\"{name}\">");
        assert_eq!(page_error(&file_page(name, "")), None, "{name}");
        assert_eq!(
            page_error(&file_page(name, &repeated)),
            None,
            "{name} repeated"
        );
    }
}

#[test]
fn a_message_beside_a_file_name_is_found() {
    assert_eq!(
        page_error(&file_page("wait", "<p>You must wait 5 minutes</p>")),
        Some(IpBlocked(300))
    );
    assert_eq!(
        page_error(&file_page("software error.zip", "<p>File not found</p>")),
        Some(Offline)
    );
    let ready = file_page("click here to download.exe", "<p>IP locked</p>");
    assert_eq!(page_error(&ready), Some(IpBlocked(LOCK)));
}

#[test]
fn a_stated_time_is_used() {
    assert_eq!(
        message("You must wait <b>14</b> minutes"),
        Some(IpBlocked(840))
    );
    assert_eq!(
        message("You must wait 14 minutes. IP locked"),
        Some(IpBlocked(840))
    );
    assert_eq!(
        message("IP locked, will be unlocked within 3h"),
        Some(IpBlocked(10_800))
    );
    assert_eq!(
        message("will be unlocked within 999999999999999999999h"),
        Some(IpBlocked(86_400))
    );
    assert_eq!(message("will be unlocked within -"), Some(IpBlocked(LOCK)));
    assert_eq!(message("You must wait 0 minutes"), Some(IpBlocked(PAUSE)));
    // A time in another sentence or block is about something else.
    assert_eq!(
        message("You must wait. Premium starts in 5 seconds"),
        Some(IpBlocked(PAUSE))
    );
    assert_eq!(
        message("You must wait</div><div>5 seconds"),
        Some(IpBlocked(PAUSE))
    );
}

#[test]
fn a_time_about_something_else_is_no_wait() {
    let text = "You must wait: free for 24 hours a day";
    assert_eq!(message(text), Some(IpBlocked(PAUSE)));
}

#[test]
fn rules_beside_an_offered_file_are_hints_until_the_form_is_sent() {
    for (rules, expected) in [
        (NOT_YOUR_TURN, Some(IpBlocked(PAUSE))),
        (GUESTS_FULL, Some(NoFreeSlots)),
    ] {
        for rule in rules {
            let page = file_page("a.rar", &format!("<p>{rule}</p>"));
            assert_eq!(super::page_error(&page, FilePage), None, "{rule}");
            assert_eq!(super::page_error(&page, Answer), expected, "{rule}");
            assert_eq!(
                page_error(&page.replace("<form", "<div")),
                expected,
                "{rule}"
            );
        }
    }
    let locked = file_page("a.rar", "<p>IP locked</p>");
    assert_eq!(page_error(&locked), Some(IpBlocked(LOCK)));
}

#[test]
fn overlaps_have_a_fixed_winner() {
    for (text, expected) in [
        (
            "Click here to download. You can download only one file at a time",
            None,
        ),
        ("Software error: file not found", Some(ServerError(PAUSE))),
        (
            "File not found. Without premium, you must wait between downloads",
            Some(Offline),
        ),
        (
            "The owner has reserved access to the subscribers. You must wait 5 minutes",
            Some(AccountRequired),
        ),
        (
            "Your requests are too fast, IP locked",
            Some(IpBlocked(LOCK)),
        ),
        (
            "Your requests are too fast. You must wait 10 minutes",
            Some(IpBlocked(600)),
        ),
        (
            "You already downloading some files. Please wait a few seconds before downloading new ones",
            Some(TooFast),
        ),
        (
            "You must wait. All free guest slots are currently in use",
            Some(IpBlocked(PAUSE)),
        ),
    ] {
        assert_eq!(message(text), expected, "{text}");
    }
}

#[test]
fn unknown_and_broken_pages_carry_no_message() {
    for html in [
        "",
        "<",
        "<div class=\"tier-name",
        "Gr\u{f6}\u{df}e 5 €",
        "<p>File</p><p>not found</p>",
        "<!-- ip locked -->",
    ] {
        assert_eq!(page_error(html), None, "{html}");
    }
    assert_eq!(
        message("CAN&#39;T connect\n  <b>DB</b>"),
        Some(ServerError(PAUSE))
    );
}
