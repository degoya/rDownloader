use super::*;

#[test]
fn numbers_round_up_and_saturate() {
    for (text, expected) in [
        ("123.45", Some(124)),
        (" 60 ", Some(60)),
        ("60.00", Some(60)),
        ("0.1", Some(1)),
        ("99999999999999999999999999.5", Some(u64::MAX)),
        ("", None),
        (".", None),
        ("-5", None),
        ("1e9", None),
        ("NaN", None),
        ("1.2.3", None),
        ("zw\u{f6}lf", None),
    ] {
        assert_eq!(round_up(text), expected, "{text}");
    }
}

#[test]
fn durations_are_read_directly_after_the_phrase() {
    for (text, expected) in [
        ("wait 1h", Some(3600)),
        ("Wait: 15 Minutes, please", Some(900)),
        ("wait at least 1 hour and 5 min", Some(3900)),
        ("wait for another 1h 10m 5s", Some(4205)),
        ("wait up to 0.5 days", Some(LONGEST)),
        ("wait 1 day", Some(LONGEST)),
        ("wait 2 minutes. wait 3 minutes", Some(180)),
        ("wait 5 minutes, then 3 hours more", Some(300)),
        ("wait 1 hour, 2 files", Some(3600)),
        ("wait 99999999999999999999999 hours", Some(LONGEST)),
        ("wait: free for 24 hours a day", None),
        ("wait for another download in 5 minutes", None),
        ("wait. 5 minutes", None),
        ("wait\n5 minutes", None),
        ("wait 0 minutes", None),
        ("wait 5 GB", None),
        ("wait 5 gr\u{f6}\u{df}e", None),
        ("wait", None),
        ("5 minutes", None),
    ] {
        assert_eq!(duration_after(text, "wait"), expected, "{text}");
    }
}

#[test]
fn the_steps_grow() {
    let steps = [BRIEF, PAUSE, LOCK, ALLOWANCE, LONGEST];
    assert!(steps.is_sorted_by(|a, b| a < b));
}
