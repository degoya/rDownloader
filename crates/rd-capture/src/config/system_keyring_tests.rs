//! What a read of the keyring means and when the agent reads by itself (RD-1680-03). Nothing here
//! reaches a real keyring or a session bus.

use super::{
    Door, Gate, KeyringRead, Reader, classify,
    keychain::{code_of, door_of},
};

fn cause() -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(std::io::Error::other("the platform"))
}

#[test]
fn a_locked_keyring_is_not_a_missing_token() {
    for error in [
        keyring::Error::NoStorageAccess(cause()),
        keyring::Error::PlatformFailure(cause()),
        keyring::Error::NoDefaultStore,
    ] {
        assert!(classify(Err(error)) == KeyringRead::Closed);
    }
    assert!(classify(Err(keyring::Error::NoEntry)) == KeyringRead::Missing);
    assert!(classify(Err(keyring::Error::BadEncoding(vec![0xff]))) == KeyringRead::Missing);
    assert!(classify(Ok("  ".to_owned())) == KeyringRead::Missing);
    assert!(classify(Ok("a-token".to_owned())) == KeyringRead::Token("a-token".to_owned()));
}

/// A read may ask the person, so the agent makes one for every time the keyring opens.
#[test]
fn the_agent_reads_once_each_time_the_keyring_opens() {
    let mut gate = Gate::default();
    assert!(!gate.lets_through(Door::Closed));
    assert!(gate.lets_through(Door::Open));
    assert!(!gate.lets_through(Door::Open), "still open, already read");
    assert!(!gate.lets_through(Door::Closed));
    assert!(gate.lets_through(Door::Open), "opened again");
    assert!(gate.lets_through(Door::NeverAsks));
    assert!(gate.lets_through(Door::NeverAsks));
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn the_lock_is_read_from_the_default_collection() {
    use super::secret_service::door_through;

    const LOGIN: &str = "/org/freedesktop/secrets/collection/login";
    let bus = |locked: &'static str| {
        move |arguments: &[&str]| -> Option<String> {
            if arguments.contains(&"ReadAlias") {
                return Some(format!("o \"{LOGIN}\"\n"));
            }
            assert!(arguments.contains(&LOGIN), "{arguments:?}");
            Some(locked.to_owned())
        }
    };
    assert_eq!(door_through(bus("b false\n")), Door::Open);
    assert_eq!(door_through(bus("b true\n")), Door::Closed);
    assert_eq!(door_through(bus("")), Door::Closed);
    // No service, and a service without a default collection.
    assert_eq!(door_through(|_| None), Door::Closed);
    assert_eq!(door_through(|_| Some("o \"/\"\n".to_owned())), Door::Closed);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn the_reading_process_answers_by_its_exit_code() {
    use super::secret_service::answer_of;

    assert!(answer_of(Some(0), b"a-token".to_vec()) == KeyringRead::Token("a-token".to_owned()));
    assert!(answer_of(Some(0), Vec::new()) == KeyringRead::Closed);
    assert!(answer_of(Some(3), Vec::new()) == KeyringRead::Missing);
    assert!(answer_of(Some(4), Vec::new()) == KeyringRead::Closed);
    assert!(answer_of(None, b"cut".to_vec()) == KeyringRead::Closed);
}

/// The process asked on macOS answers by its exit code; the agent reads once after "readable" and
/// not at all after any other answer.
#[test]
fn only_a_readable_answer_leads_to_a_read_and_to_one() {
    let token = || KeyringRead::Token("a-token".to_owned());
    // What the agent gets for an exit code, and how often it read.
    let look = |reader: &Reader, code: Option<i32>| {
        let mut reads = 0;
        let found = reader.look(door_of(code), || {
            reads += 1;
            token()
        });
        (found, reads)
    };
    let readable = Some(code_of(&token()));
    let empty = Some(code_of(&KeyringRead::Missing));
    let closed = Some(code_of(&KeyringRead::Closed));

    let reader = Reader::default();
    assert!(look(&reader, closed) == (KeyringRead::Closed, 0));
    assert!(look(&reader, empty) == (KeyringRead::Missing, 0));
    // No answer in time, and what a program ends with that does not know the question.
    for code in [None, Some(0), Some(1), Some(2)] {
        assert!(look(&reader, code) == (KeyringRead::Closed, 0), "{code:?}");
    }
    assert!(look(&reader, readable) == (token(), 1));
    assert!(look(&reader, readable) == (KeyringRead::Closed, 0));
}

/// A look of the agent's own ends, also when the process it asks does not.
#[cfg(unix)]
#[test]
fn a_process_that_does_not_answer_is_ended() {
    use std::{process::Command, time::Duration};

    use super::keychain::code_within;

    let code =
        |script: &str, limit| code_within(Command::new("/bin/sh").args(["-c", script]), limit);
    // Without the limit this one would answer after ten minutes.
    assert_eq!(code("exec sleep 600", Duration::from_millis(200)), None);
    assert_eq!(code("exit 5", Duration::from_secs(60)), Some(5));
}

#[cfg(target_os = "macos")]
#[path = "keychain_tests.rs"]
mod throwaway_keychain;
