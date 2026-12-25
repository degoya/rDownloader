//! The question whether the token can be read, against a real macOS keychain (RD-1680-03): a throwaway file in a temporary
//! directory with a password of its own, never the default or the login keychain. macOS puts a
//! keychain made like this into no search list, so removing the directory is all the cleaning up.
//!
//! No step can open a dialog: whatever this process does with the keychain runs with the dialogs
//! switched off, so it is also opened that way, and the `security` tool only gets steps that need
//! no answer. All of it runs beside a deadline.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use security_framework::{
    base::{Error, Result},
    os::macos::keychain::{CreateOptions, SecKeychain},
};

use super::super::{
    Door,
    keychain::{answer, door_of},
};

const PASSWORD: &str = "throwaway";
const SERVICE: &str = "rDownloader Capture test";
const OWN: &str = "own-token";
const FOREIGN: &str = "foreign-token";

/// `errSecInteractionNotAllowed` and `errSecAuthFailed`: the two answers macOS has for a read that
/// would have asked.
const REFUSED: [i32; 2] = [-25308, -25293];
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// The keychain's directory, removed at the end whatever the test came to.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch() -> Scratch {
    // The path without links, so that `security` and this process name the same keychain.
    let temporary = std::env::temp_dir().canonicalize().expect("the directory");
    let directory = temporary.join(format!("rd-capture-keychain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create the scratch directory");
    Scratch(directory)
}

fn security(arguments: &[&str], keychain: &Path) {
    let output = Command::new("/usr/bin/security")
        .args(arguments)
        .arg(keychain)
        .stdin(Stdio::null())
        .output()
        .expect("run security");
    assert!(output.status.success(), "{arguments:?}: {output:?}");
}

fn without_dialogs<T>(step: impl FnOnce() -> Result<T>) -> T {
    let _off = SecKeychain::disable_user_interaction().expect("switch the dialogs off");
    step().expect("a step that needs no dialog")
}

/// What the agent is told about the entry of `account`.
fn door(keychain: &Path, account: &str) -> Door {
    let read = || {
        let (password, _) = SecKeychain::open(keychain)?.find_generic_password(SERVICE, account)?;
        Ok(password.to_vec())
    };
    let code = answer(|| {
        read()
            .map(|password| String::from_utf8(password).expect("text"))
            // As `keyring` reports it.
            .map_err(|error: Error| match error.code() {
                NOT_FOUND => keyring::Error::NoEntry,
                status => {
                    assert!(REFUSED.contains(&status), "status {status}");
                    keyring::Error::PlatformFailure(Box::new(error))
                }
            })
    });
    assert!(
        SecKeychain::user_interaction_allowed().expect("the setting"),
        "the dialogs are back after the question"
    );
    door_of(Some(code))
}

fn the_answers_follow_the_lock() {
    let directory = scratch();
    let path = directory.0.join("throwaway.keychain-db");
    let mut keychain = without_dialogs(|| {
        let keychain = CreateOptions::new().password(PASSWORD).create(&path)?;
        keychain.add_generic_password(SERVICE, OWN, b"a-token")?;
        Ok(keychain)
    });
    assert_eq!(door(&path, OWN), Door::Open);
    assert_eq!(door(&path, "nobody"), Door::Empty);

    security(&["lock-keychain"], &path);
    assert_eq!(door(&path, OWN), Door::Closed, "locked, not empty");

    without_dialogs(|| keychain.unlock(Some(PASSWORD)));
    assert_eq!(door(&path, OWN), Door::Open);
    let password = without_dialogs(|| {
        let (password, _) = keychain.find_generic_password(SERVICE, OWN)?;
        Ok(password.to_vec())
    });
    assert_eq!(password, b"a-token", "the read after the answer");

    // An item of another program, which macOS would ask about although the keychain is open.
    security(
        &[
            "add-generic-password",
            "-s",
            SERVICE,
            "-a",
            FOREIGN,
            "-w",
            "another-token",
        ],
        &path,
    );
    assert_eq!(door(&path, FOREIGN), Door::Closed);
}

#[test]
fn the_question_is_answered_by_an_open_keychain_and_never_asks() {
    let (done, finished) = mpsc::channel();
    let steps = std::thread::spawn(move || {
        the_answers_follow_the_lock();
        let _ = done.send(());
    });
    match finished.recv_timeout(Duration::from_secs(60)) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("a step did not answer"),
        // Ended, or panicked: the join says which.
        _ => steps.join().expect("the steps"),
    }
}
