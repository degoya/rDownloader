//! A disk that takes no more bytes, for one test (RD-1650-03).
//!
//! A real full disk needs a file system of its own. The process limit on file sizes fails the
//! same `write` calls at a chosen moment, through every path the code opens itself. Lowering it
//! concerns the whole process, and the signal that goes with it has to be ignored before the
//! process starts, so the test runs in a second process of its own binary:
//!
//! ```ignore
//! #[tokio::test]
//! async fn a_failed_write_arrives() {
//!     if full_disk::in_own_process("tests::a_failed_write_arrives") {
//!         return;
//!     }
//!     // set up, then:
//!     full_disk::files_end_at(0);
//! }
//! ```

use std::process::{Command, Stdio};

/// Set on the second process only.
const CHILD: &str = "RD_TEST_FULL_DISK_CHILD";

/// Runs `test` (its module path without the crate) once more in a process of its own and answers
/// `true`: the caller is done. Answers `false` in that second process, where the test's body runs.
///
/// # Panics
///
/// When the second process does not run exactly this test, or the test fails in it.
#[must_use]
pub fn in_own_process(test: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    // An ignored SIGXFSZ stays ignored across `exec`; a write past the limit then answers an
    // error instead of ending the process.
    let output = Command::new("sh")
        .args(["-c", "trap '' XFSZ; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .output()
        .expect("start the test binary again");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test} in its own process: {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

/// From here on no file of this process takes a byte at or past offset `bytes`. Only in the
/// process [`in_own_process`] started.
///
/// # Panics
///
/// When called in any other process, or when `prlimit` (util-linux) is missing or refuses.
pub fn files_end_at(bytes: u64) {
    assert!(
        std::env::var_os(CHILD).is_some(),
        "the limit would hold for every test of this process"
    );
    let status = Command::new("prlimit")
        .args(["--pid", &std::process::id().to_string()])
        .arg(format!("--fsize={bytes}:"))
        .status()
        .expect("start prlimit");
    assert!(status.success(), "prlimit: {status}");
}
