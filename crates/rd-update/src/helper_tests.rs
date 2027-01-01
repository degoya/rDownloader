use super::*;

const ID: &str = "0123456789abcdef0123456789abcdef";

fn folders() -> (tempfile::TempDir, Helper) {
    let root = tempfile::tempdir().expect("tempdir");
    for folder in ["request", "status"] {
        std::fs::create_dir(root.path().join(folder)).expect("folder");
    }
    let helper = Helper::at(root.path());
    (root, helper)
}

fn says(root: &tempfile::TempDir, file: &str, text: &str) {
    std::fs::write(root.path().join("status").join(file), text).expect("status");
}

#[test]
fn without_both_folders_there_is_no_helper() {
    let (root, helper) = folders();
    assert!(helper.configured());
    std::fs::remove_dir(root.path().join("status")).expect("remove");
    assert!(!helper.configured());
}

#[test]
fn the_note_is_three_lines_and_nothing_else_fits_in() {
    let (root, helper) = folders();
    let now = Timestamp::from_unix_seconds(1_800_000_000).expect("time");
    helper.ask(ID, "1.78.0", now).expect("ask");
    assert_eq!(
        std::fs::read_to_string(root.path().join("request/update")).expect("note"),
        format!("id={ID}\nat=1800000000\nversion=1.78.0\n")
    );
    assert!(helper.note_waits());
    helper.withdraw().expect("withdraw");
    helper.withdraw().expect("a second time");
    assert!(!helper.note_waits());
    for (id, version) in [
        (ID, "1.78.0\ncommand=x"),
        (ID, "v1.78.0"),
        (ID, "latest"),
        ("../x", "1.78.0"),
        ("", "1.78.0"),
    ] {
        assert!(helper.ask(id, version, now).is_err(), "{id} {version}");
    }
    assert!(!helper.note_waits());
}

#[test]
fn a_helper_is_ready_while_it_gives_signs_of_life() {
    let (root, helper) = folders();
    let now = Timestamp::now();
    let seen = now.unix_seconds();
    assert_eq!(helper.presence(now).readiness, Readiness::Silent);
    for (text, expected) in [
        (
            format!("protocol=1\nseen={seen}\nblocked=\nuntil=\n"),
            Readiness::Ready,
        ),
        (
            format!("protocol=1\nseen={}\nblocked=\n", seen - 301),
            Readiness::Silent,
        ),
        (
            format!("protocol=2\nseen={seen}\nblocked=\n"),
            Readiness::Outdated,
        ),
        (
            format!("protocol=1\nseen={seen}\nblocked=setup\n"),
            Readiness::Setup,
        ),
        (
            format!("protocol=1\nseen={seen}\nblocked=<b>x</b>\n"),
            Readiness::Setup,
        ),
        (
            format!("protocol=1\nseen={seen}\nblocked=busy\nuntil=\n"),
            Readiness::Busy,
        ),
        ("rubbish".to_owned(), Readiness::Silent),
    ] {
        says(&root, "helper", &text);
        assert_eq!(helper.presence(now).readiness, expected, "{text}");
    }
    says(
        &root,
        "helper",
        &format!(
            "protocol=1\nseen={seen}\nblocked=quiet_time\nuntil={}\n",
            seen + 60
        ),
    );
    let presence = helper.presence(now);
    assert_eq!(presence.readiness, Readiness::QuietTime);
    assert_eq!(presence.until.map(Timestamp::unix_seconds), Some(seen + 60));
}

#[test]
fn a_run_is_read_back_in_fixed_words_only() {
    let (root, helper) = folders();
    assert_eq!(helper.last_run(), None);
    let run = |state: &str, reason: &str| {
        says(
            &root,
            "run",
            &format!(
                "id={ID}\nstate={state}\nreason={reason}\nfrom=1.77.0\ntarget=1.78.0\nstarted=1800000000\nat=1800000060\n"
            ),
        );
        helper.last_run()
    };
    let done = run("done", "").expect("run");
    assert_eq!((done.state, done.reason), (RunState::Done, None));
    assert_eq!((done.id.as_str(), done.target.as_str()), (ID, "1.78.0"));
    let failed = run("refused", "busy").expect("run");
    assert_eq!(
        (failed.state, failed.reason),
        (RunState::Failed, Some("update.helper_busy"))
    );
    let unknown = run("failed", "password=hunter2").expect("run");
    assert_eq!(unknown.reason, Some("update.helper_refused"));
    assert_eq!(run("exploded", ""), None);
    says(
        &root,
        "run",
        "state=done\nid=<script>\ntarget=<b>\nstarted=1\nat=2\n",
    );
    let odd = helper.last_run().expect("run");
    assert_eq!((odd.id.as_str(), odd.target.as_str()), ("", ""));
}
