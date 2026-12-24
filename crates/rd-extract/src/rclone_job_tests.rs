//! What rclone is called with and what is read from its log.

use super::{
    UploadContext, UploadMode, around, bwlimit, command, destination, parse_stats_line, percent,
};

#[test]
fn parses_json_log_stats_lines() {
    let line = r#"{"level":"info","msg":"...","stats":{"bytes":512,"totalBytes":2048,"transferring":[{"name":"a.bin"}]},"time":"2026-01-01T00:00:00Z"}"#;
    assert_eq!(parse_stats_line(line), Some((512, Some(2048))));
    assert_eq!(percent(512, Some(2048)), Some(25));
    assert_eq!(parse_stats_line(r#"{"level":"error","msg":"boom"}"#), None);
    assert_eq!(parse_stats_line("plain text"), None);
    // Unknown totals must not break the parse.
    assert_eq!(
        parse_stats_line(r#"{"stats":{"bytes":7}}"#),
        Some((7, None))
    );
    assert_eq!(percent(7, None), None);
    assert_eq!(percent(7, Some(0)), None);
}

#[test]
fn the_folder_goes_below_the_remote_that_is_listed() {
    for (remote, around_it) in [
        ("gdrive:downloads/", "gdrive:downloads/"),
        ("gdrive:downloads", "gdrive:downloads/"),
        ("gdrive:", "gdrive:/"),
    ] {
        assert_eq!(around(remote), around_it);
        assert_eq!(
            destination(remote, "Release"),
            format!("{around_it}Release")
        );
    }
    assert_eq!(UploadMode::from_setting("MOVE"), UploadMode::Move);
    assert_eq!(UploadMode::from_setting("weird"), UploadMode::Copy);
}

fn arguments(bwlimit: Option<u64>) -> Vec<String> {
    args_of(
        UploadMode::Copy,
        std::path::Path::new("/downloads/Release"),
        bwlimit,
        "gdrive:downloads/Release",
        None,
    )
}

fn args_of(
    mode: UploadMode,
    directory: &std::path::Path,
    bwlimit: Option<u64>,
    target: &str,
    only: Option<&[String]>,
) -> Vec<String> {
    let context = UploadContext {
        remote: "gdrive:downloads",
        mode,
        package_name: "Release",
        directory,
        only,
        executable: None,
        vendor_directory: None,
        bwlimit,
    };
    command(std::path::Path::new("rclone"), &context, target)
        .as_std()
        .get_args()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn the_upload_limit_reaches_rclone_as_bwlimit_in_bytes() {
    let arguments = arguments(Some(1_500_000));
    let at = arguments
        .iter()
        .position(|argument| argument == "--bwlimit")
        .expect("--bwlimit is passed");
    assert_eq!(arguments[at + 1], "1500000B");
    // A flag, so it has to come before the `--` that ends them.
    let end = arguments
        .iter()
        .position(|argument| argument == "--")
        .expect("--");
    assert!(at < end, "{arguments:?}");
}

#[test]
fn an_unlimited_upload_passes_no_bwlimit() {
    assert!(
        !arguments(None)
            .iter()
            .any(|argument| argument == "--bwlimit")
    );
    assert_eq!(bwlimit(Some(0)), None);
}

#[test]
fn every_flag_comes_before_the_paths() {
    let directory = std::path::Path::new("-release");
    let files = ["film.mkv".to_owned()];
    for (mode, only) in [
        (UploadMode::Copy, None),
        (UploadMode::Move, Some(&files[..])),
    ] {
        let arguments = args_of(mode, directory, None, "gdrive:-x", only);
        let separator = arguments.iter().position(|a| a == "--").expect("separator");
        assert_eq!(arguments[separator + 1..], ["-release", "gdrive:-x"]);
        assert_eq!(arguments[0], mode.verb());
    }
}

/// RD-1650-05: the whole folder goes without what is unfinished; a list stands alone, because
/// rclone refuses another filter beside it.
#[test]
fn rclone_is_told_what_to_leave_out_or_what_to_take() {
    let directory = std::path::Path::new("/downloads/Release");
    let whole = args_of(UploadMode::Copy, directory, None, "gdrive:x", None);
    let excluded: Vec<&str> = whole
        .windows(2)
        .filter(|pair| pair[0] == "--exclude")
        .map(|pair| pair[1].as_str())
        .collect();
    assert_eq!(excluded, crate::upload_shared::rclone_excludes());
    assert!(!whole.iter().any(|a| a == "--files-from-raw"));

    let files = ["film.mkv".to_owned()];
    let listed = args_of(UploadMode::Move, directory, None, "gdrive:x", Some(&files));
    assert!(
        listed
            .windows(2)
            .any(|pair| pair == ["--files-from-raw", "-"]),
        "{listed:?}"
    );
    assert!(!listed.iter().any(|a| a == "--exclude"));
}
