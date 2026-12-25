//! How a start that took an interrupted update back continues (RD-1680-03).

use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};

use super::start_previous;

/// Set for the process this test starts from itself; holds the file the previous version writes.
const PROBE: &str = "RD_CAPTURE_START_PREVIOUS_PROBE";

/// The previous version runs in the process that was started, which is the one systemd and launchd
/// watch: they end the agent with it. A shell that writes its process id stands in for it.
#[test]
fn the_previous_version_continues_in_the_same_process() {
    if let Some(out) = std::env::var_os(PROBE) {
        let args = [
            OsString::from("-c"),
            OsString::from("echo $$ > \"$0.part\" && mv \"$0.part\" \"$0\""),
            out,
        ];
        assert!(start_previous(Path::new("/bin/sh"), &args));
        return;
    }
    let directory =
        std::env::temp_dir().join(format!("rd-capture-previous-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create the scratch directory");
    let out = directory.join("pid");
    let mut started = std::process::Command::new(std::env::current_exe().expect("this program"))
        .args([
            "--exact",
            "self_update::updater::tests::the_previous_version_continues_in_the_same_process",
        ])
        .env(PROBE, &out)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("start the agent's stand-in");
    let expected = started.id();
    assert!(started.wait().expect("it ends").success());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !out.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = std::fs::read_to_string(&out).expect("the previous version ran");
    assert_eq!(pid.trim(), expected.to_string(), "the same process");
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn a_previous_version_that_cannot_start_leaves_this_one_running() {
    assert!(!start_previous(
        Path::new("/nowhere/rdownloader-capture"),
        &[]
    ));
}
