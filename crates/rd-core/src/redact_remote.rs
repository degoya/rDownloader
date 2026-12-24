//! What may be shown of an upload target (`remote:path`).
//!
//! rclone accepts connection parameters between the name and the colon
//! (`name,key=value:path`), and a parameter can be a login. The name and the path say where a
//! file goes; the parameters are for rclone alone.

use sha2::{Digest as _, Sha256};

use crate::{REDACTION_PLACEHOLDER, redact_text};

/// The upload target as a person may read it: the connection parameters replaced, an address in
/// the path redacted like any other. A target with neither comes back byte for byte.
#[must_use]
pub fn redact_remote(remote: &str) -> String {
    let start = usize::from(remote.starts_with(':'));
    let Some(end) = remote[start..].find([',', ':']).map(|at| start + at) else {
        return redact_text(remote);
    };
    if remote.as_bytes()[end] == b':' {
        return redact_text(remote);
    }
    let path = remote_path(&remote[end..]);
    format!(
        "{},{REDACTION_PLACEHOLDER}{}",
        &remote[..end],
        redact_text(path)
    )
}

/// A text that may quote `remote`, with the target replaced by what [`redact_remote`] shows and
/// the rest redacted as free text.
#[must_use]
pub fn redact_remote_in(text: &str, remote: &str) -> String {
    if remote.is_empty() {
        return redact_text(text);
    }
    redact_text(&text.replace(remote, &redact_remote(remote)))
}

/// What an upload target is recorded under where two targets have to be told apart: the target as
/// [`redact_remote`] shows it, and when that leaves something out, a hash of the whole behind it.
/// A slash at the end says nothing.
#[must_use]
pub fn remote_place(remote: &str) -> String {
    let remote = remote.trim().trim_end_matches('/');
    let shown = redact_remote(remote);
    if shown == remote {
        return shown;
    }
    format!("{shown}#{}", hex::encode(Sha256::digest(remote)))
}

/// From the colon that ends the parameters on; empty when there is none. A colon inside a quoted
/// value does not end them, and a doubled quote (rclone's escape) closes and opens again.
fn remote_path(parameters: &str) -> &str {
    let mut quote: Option<char> = None;
    for (at, character) in parameters.char_indices() {
        match (quote, character) {
            (Some(open), _) if open == character => quote = None,
            (None, '"' | '\'') => quote = Some(character),
            (None, ':') => return &parameters[at..],
            _ => {}
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::{redact_remote, redact_remote_in, remote_place};

    #[test]
    fn two_targets_are_two_places_and_no_parameter_is_in_one() {
        assert_eq!(remote_place("nas:films/"), "nas:films");
        assert_eq!(remote_place("nas:"), "nas:");
        let one = remote_place("nas,pass=INVENTED1:films");
        assert!(one.starts_with("nas,[redacted]:films#"), "{one}");
        assert!(!one.contains("INVENTED1"), "{one}");
        assert_eq!(one, remote_place("nas,pass=INVENTED1:films/"));
        assert_ne!(one, remote_place("nas,pass=INVENTED2:films"));
    }

    #[test]
    fn a_plain_target_is_shown_as_it_is() {
        for plain in [
            "gdrive:films",
            "gdrive:",
            "plugin:recording/https://dav.example/in",
            "object-storage:p1/media/films",
        ] {
            assert_eq!(redact_remote(plain), plain);
        }
    }

    #[test]
    fn connection_parameters_are_replaced_and_name_and_path_stay() {
        for (remote, shown) in [
            (
                "nas,secret_access_key=INVENTED1:films",
                "nas,[redacted]:films",
            ),
            (
                "nas,user=ann,pass='INVENTED:1',tls:films/new",
                "nas,[redacted]:films/new",
            ),
            ("nas,pass=\"INV\"\":ENTED1\":films", "nas,[redacted]:films"),
            (":ftp,pass=INVENTED1:films", ":ftp,[redacted]:films"),
            ("nas,pass=INVENTED1", "nas,[redacted]"),
        ] {
            assert_eq!(redact_remote(remote), shown);
            assert_eq!(redact_remote(shown), shown, "a second pass changes nothing");
        }
    }

    #[test]
    fn an_address_in_the_path_loses_its_login() {
        let shown = redact_remote("plugin:dav/https://ann:INVENTED1@dav.example/in");
        assert!(!shown.contains("INVENTED1"), "{shown}");
        assert!(shown.contains("dav.example/in"), "{shown}");
    }

    #[test]
    fn a_text_that_quotes_the_target_shows_only_its_name_and_path() {
        let remote = "nas,pass=INVENTED1:films";
        assert_eq!(
            redact_remote_in("copy to nas,pass=INVENTED1:films/a failed", remote),
            "copy to nas,[redacted]:films/a failed"
        );
        assert_eq!(redact_remote_in("nothing here", ""), "nothing here");
    }
}
