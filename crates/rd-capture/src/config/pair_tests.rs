//! Address and token always belong together (RD-1680-03), whatever interrupts the storing of a link
//! or runs beside it. The keyring is a value of the test's own.

use std::path::Path;

use super::{scratch, service};
use crate::config::{Found, KeyringRead, find_in, save_in, write_public_config};

const FIRST: &str = "https://first.example/";
const SECOND: &str = "https://second.example/";

fn token(letter: &str) -> String {
    letter.repeat(32)
}

/// The address and the token a run gets, with `keyring` holding what was stored there.
fn pair(directory: &Path, keyring: Option<&str>) -> Option<(String, String)> {
    let read = || {
        keyring.map_or(KeyringRead::Missing, |value| {
            KeyringRead::Token(value.to_owned())
        })
    };
    match find_in(directory, None, None, read).expect("find") {
        Found::Linked(connection) => Some((connection.service.to_string(), connection.token)),
        _ => None,
    }
}

fn of(address: &str, letter: &str) -> Option<(String, String)> {
    Some((address.to_owned(), token(letter)))
}

/// Links `directory` with the first address and returns what the keyring then holds.
fn linked_first(directory: &Path) -> String {
    let mut kept = String::new();
    save_in(directory, &service(FIRST), &token("a"), |value| {
        value.clone_into(&mut kept);
        Ok(())
    })
    .expect("the first link");
    kept
}

/// A link as 1.67 stored it: the address in `capture.json`, the bare token in the keyring.
fn linked_by_1_67(directory: &Path) -> String {
    write_public_config(directory, &service(FIRST)).expect("the address");
    token("a")
}

#[test]
fn a_link_made_while_the_keyring_is_read_does_not_mix_with_the_one_before() {
    for before in [linked_first, linked_by_1_67] {
        let directory = scratch("pair-look");
        let old = before(&directory);
        let found = find_in(&directory, None, None, || {
            save_in(&directory, &service(SECOND), &token("b"), |_| Ok(())).expect("the new link");
            KeyringRead::Token(old.clone())
        })
        .expect("find");
        let Found::Linked(connection) = found else {
            panic!("the first link was read");
        };
        assert_eq!(connection.service.as_str(), FIRST);
        assert_eq!(connection.token, token("a"));
        std::fs::remove_dir_all(&directory).expect("clean up");
    }
}

/// Wherever storing the second link stops, a run finds one of the two links as a whole.
#[test]
fn a_link_stored_in_part_is_never_a_mix_of_two() {
    for before in [linked_first, linked_by_1_67] {
        let directory = scratch("pair-stop");
        let old = before(&directory);
        let mut new = String::new();
        save_in(&directory, &service(SECOND), &token("b"), |value| {
            // Stopped before the keyring took it: on Unix a token file may have it already.
            let now = pair(&directory, Some(&old));
            assert!(now == of(FIRST, "a") || now == of(SECOND, "b"), "{now:?}");
            // Stopped right after.
            assert_eq!(pair(&directory, Some(value)), of(SECOND, "b"));
            value.clone_into(&mut new);
            Ok(())
        })
        .expect("the new link");
        assert_eq!(pair(&directory, Some(&new)), of(SECOND, "b"));
        std::fs::remove_dir_all(&directory).expect("clean up");
    }
}

/// No store took the new token: the link before stays as it was.
#[test]
fn a_link_whose_token_was_not_stored_changes_nothing() {
    for before in [linked_first, linked_by_1_67] {
        let directory = scratch("pair-failed");
        let old = before(&directory);
        // In the way of the token file, where there is one.
        std::fs::create_dir(directory.join("capture.token.tmp")).expect("block the file");
        save_in(&directory, &service(SECOND), &token("b"), |_| {
            Err(anyhow::anyhow!("locked"))
        })
        .expect_err("nothing took the token");
        assert_eq!(pair(&directory, Some(&old)), of(FIRST, "a"));
        std::fs::remove_dir_all(&directory).expect("clean up");
    }
}

/// The token is stored, its address in `capture.json` is not: the token brings its own.
#[test]
fn a_stored_token_brings_its_address() {
    let directory = scratch("pair-address");
    linked_first(&directory);
    let mut new = String::new();
    save_in(&directory, &service(SECOND), &token("b"), |value| {
        value.clone_into(&mut new);
        Ok(())
    })
    .expect("the new link");
    write_public_config(&directory, &service(FIRST)).expect("as before the new link");
    assert_eq!(pair(&directory, Some(&new)), of(SECOND, "b"));
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// An address given for a run is the person's own choice: it is used with the stored token, whether
/// the store names an address or not.
#[test]
fn an_address_given_for_a_run_is_used_with_the_stored_token() {
    let directory = scratch("pair-given");
    let stored = linked_first(&directory);
    for value in [stored, token("a")] {
        let found = find_in(&directory, Some(service(SECOND)), None, || {
            KeyringRead::Token(value.clone())
        })
        .expect("find");
        let Found::Linked(connection) = found else {
            panic!("the stored token was read");
        };
        assert_eq!(connection.service.as_str(), SECOND);
        assert_eq!(connection.token, token("a"));
    }
    std::fs::remove_dir_all(&directory).expect("clean up");
}
