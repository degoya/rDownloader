use url::Url;

use super::{
    Found, KeyringRead, about_page, ensure_transport_is_safe, find_in, load_from,
    read_public_config, stored_service_in,
    token_file::{discard_fallback_token, store_token},
    write_public_config,
};

#[path = "config/pair_tests.rs"]
mod pair;

/// Linux has a folder of the agent's own, not the generic `capture` (RD-1430-08).
#[cfg(target_os = "linux")]
#[test]
fn the_linux_configuration_lives_in_a_folder_named_after_the_agent() {
    let directory = super::config_directory().expect("a home directory");
    assert_eq!(
        directory.file_name(),
        Some(std::ffi::OsStr::new("rdownloader-capture")),
        "{}",
        directory.display()
    );
}

/// Windows keeps `rDownloader\Capture` (RD-1430-08 changed only Linux).
#[cfg(windows)]
#[test]
fn the_windows_configuration_stays_under_rdownloader_capture() {
    let directory = super::config_directory().expect("a profile directory");
    assert!(
        directory.ends_with(
            std::path::Path::new("rDownloader")
                .join("Capture")
                .join("config")
        ),
        "{}",
        directory.display()
    );
}

/// macOS keeps `org.rDownloader.Capture` (RD-1430-08 changed only Linux).
#[cfg(target_os = "macos")]
#[test]
fn the_macos_configuration_stays_under_its_bundle_name() {
    let directory = super::config_directory().expect("a home directory");
    assert_eq!(
        directory.file_name(),
        Some(std::ffi::OsStr::new("org.rDownloader.Capture")),
        "{}",
        directory.display()
    );
}

fn service(address: &str) -> Url {
    Url::parse(address).expect("a valid service URL")
}

/// A fresh directory of this test's own, so nothing reaches the real configuration.
fn scratch(name: &str) -> std::path::PathBuf {
    let directory =
        std::env::temp_dir().join(format!("rd-capture-config-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create the scratch directory");
    directory
}

/// The defect: a successful pairing left an older plaintext token on disk, and `load` falls
/// back to exactly that file whenever the keyring cannot be read.
#[test]
fn a_successful_keyring_write_takes_the_plaintext_token_with_it() {
    let directory = scratch("keyring-write");
    let path = directory.join("capture.token");
    std::fs::write(&path, "an-older-token-that-was-revoked").expect("write the old token");

    store_token(&directory, &"n".repeat(32), |_| Ok(())).expect("store the token");
    assert!(
        !path.exists(),
        "a token the keyring accepted must not stay readable on disk as well"
    );

    // Removing what is not there is not an error; pairing twice must not fail.
    discard_fallback_token(&directory).expect("a missing file is nothing to report");
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// The fallback still exists for the host that has no working keyring.
#[test]
fn a_failed_keyring_write_still_leaves_a_usable_token() {
    let directory = scratch("keyring-fail");
    let result = store_token(&directory, &"n".repeat(32), |_| {
        Err(anyhow::anyhow!("no secret service on this host"))
    });
    if cfg!(unix) {
        result.expect("the Unix fallback writes the file");
        assert!(directory.join("capture.token").exists());
    } else {
        assert!(
            result.is_err(),
            "without a keyring and without a Unix fallback there is nowhere to put it"
        );
    }
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// The token a run would use, with `keyring` answering for the system's.
fn found(directory: &std::path::Path, given: Option<&str>, keyring: KeyringRead) -> Option<String> {
    match find_in(directory, None, given.map(str::to_owned), || keyring).expect("find") {
        Found::Linked(connection) => Some(connection.token),
        Found::NoToken | Found::KeyringClosed => None,
    }
}

#[test]
fn a_token_is_found_wherever_the_only_one_is() {
    let directory = scratch("only-token");
    let keyring = || KeyringRead::Token("in-the-keyring".to_owned());
    assert_eq!(
        found(&directory, None, keyring()).as_deref(),
        Some("in-the-keyring")
    );
    assert_eq!(
        found(&directory, Some("given"), keyring()).as_deref(),
        Some("given")
    );
    assert_eq!(found(&directory, Some("   "), KeyringRead::Missing), None);
    std::fs::write(directory.join("capture.token"), "in-the-file\n").expect("write");
    assert_eq!(
        found(&directory, None, KeyringRead::Missing).as_deref(),
        Some("in-the-file")
    );
    std::fs::write(directory.join("capture.token"), " \n").expect("write");
    assert_eq!(found(&directory, None, KeyringRead::Missing), None);
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// Linked before, and the keyring does not answer: that is not "no token". An agent that was
/// never linked has nothing to wait for.
#[test]
fn a_closed_keyring_is_told_from_an_agent_without_a_token() {
    let directory = scratch("closed");
    let find = || find_in(&directory, None, None, || KeyringRead::Closed).expect("find");
    assert!(matches!(find(), Found::NoToken));
    write_public_config(&directory, &service("https://nas.example/")).expect("linked before");
    assert!(matches!(find(), Found::KeyringClosed));
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// Linking while the keyring takes nothing leaves the token before it there. Once the keyring
/// answers again, the newer one still counts.
#[cfg(unix)]
#[test]
fn the_newest_token_counts_once_the_keyring_answers_again() {
    let directory = scratch("newest");
    let old = "o".repeat(32);
    let new = "n".repeat(32);
    store_token(&directory, &new, |_| Err(anyhow::anyhow!("locked"))).expect("into the file");
    assert_eq!(
        found(&directory, None, KeyringRead::Token(old)).as_deref(),
        Some(new.as_str())
    );
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// A stop between the two stores leaves the new token in the one that is read first.
#[cfg(unix)]
#[test]
fn a_token_file_takes_the_new_token_before_the_keyring_does() {
    let directory = scratch("file-first");
    let path = directory.join("capture.token");
    std::fs::write(&path, "o".repeat(32)).expect("the token before");
    let new = "n".repeat(32);
    let mut seen = String::new();
    store_token(&directory, &new, |_| {
        seen = std::fs::read_to_string(&path).expect("still there");
        Ok(())
    })
    .expect("store");
    assert_eq!(seen, new);
    assert!(!path.exists(), "the keyring has it now");
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// A long-lived bearer token must not go out over the network in the clear by default.
#[test]
fn a_non_loopback_service_needs_https_or_the_explicit_flag() {
    for address in [
        "http://127.0.0.1:8710",
        "http://[::1]:8710",
        "http://localhost:8710",
        "https://nas.example",
        "https://192.168.0.5:8710",
    ] {
        ensure_transport_is_safe(&service(address), false)
            .unwrap_or_else(|error| panic!("{address} should be accepted: {error}"));
    }

    for address in ["http://nas.example", "http://192.168.0.5:8710"] {
        let refused = ensure_transport_is_safe(&service(address), false)
            .expect_err("plain http off this machine is refused");
        assert!(
            refused.to_string().contains("--allow-insecure-service"),
            "the refusal has to name the way out: {refused}"
        );
        ensure_transport_is_safe(&service(address), true).expect("the explicit flag accepts it");
    }
}

/// A direct write truncates the destination first, so an interruption leaves a broken file
/// behind. The temporary-file-and-rename means a failed write leaves the previous one whole.
///
/// The temporary is `rd_files::durable`'s `<name>.tmp` (RD-1560-32): blocking that name is what
/// stops the write, so the configuration goes through `rd_files::durable::write_atomically` and
/// not through a copy of it.
#[test]
fn a_failed_write_leaves_the_previous_configuration_intact() {
    let directory = scratch("atomic-write");
    write_public_config(&directory, &service("https://nas.example/")).expect("the first write");
    let before = std::fs::read(directory.join("capture.json")).expect("the written file");

    // The rename cannot happen, because the name the new content goes to is taken by a
    // directory. That stands in for every way the write can end early.
    std::fs::create_dir(directory.join("capture.json.tmp")).expect("block the temporary name");
    write_public_config(&directory, &service("https://other.example/"))
        .expect_err("the write cannot complete");

    assert_eq!(
        std::fs::read(directory.join("capture.json")).expect("the file is still there"),
        before,
        "an interrupted write must not touch the file that was already good"
    );
    assert_eq!(
        read_public_config(&directory)
            .expect("still readable")
            .expect("still there")
            .service
            .as_str(),
        "https://nas.example/"
    );
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// The silent fallback: a truncated file became `http://127.0.0.1:8710`, so an agent paired
/// against a remote host handed its bearer token to whatever was listening locally.
#[test]
fn an_unreadable_configuration_is_reported_rather_than_replaced() {
    let directory = scratch("unreadable");
    assert!(
        read_public_config(&directory)
            .expect("no file is not an error")
            .is_none(),
        "an absent file is the unpaired case, not a failure"
    );

    std::fs::write(
        directory.join("capture.json"),
        br#"{"service":"https://nas.exa"#,
    )
    .expect("write a truncated file");
    let error = read_public_config(&directory).expect_err("a truncated file is an error");
    assert!(
        error.to_string().contains("capture configuration"),
        "{error}"
    );

    // And the same through the door the HTTP client comes in by.
    let error = load_from(&directory, None, Some("t".repeat(32)))
        .err()
        .expect("load must not invent a default here");
    assert!(
        !format!("{error:?}").contains("127.0.0.1:8710"),
        "the default address must not appear as the answer: {error:?}"
    );
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// Whoever can write `capture.json` used to decide what the tray handed to the operating
/// system's "open this" and what the HTTP client sent the token to.
#[test]
fn a_foreign_scheme_reaches_neither_the_tray_nor_the_client() {
    let directory = scratch("foreign-scheme");
    std::fs::write(
        directory.join("capture.json"),
        br#"{"service":"file:///etc/passwd"}"#,
    )
    .expect("write the file");

    // The tray path.
    assert_eq!(
        stored_service_in(&directory, None),
        None,
        "an address the agent cannot speak to must not reach open::that_detached"
    );
    // The HTTP client path.
    let error = load_from(&directory, None, Some("t".repeat(32)))
        .err()
        .expect("load refuses it too");
    assert!(format!("{error:#}").contains("http or https"), "{error:#}");

    // An explicit `--service` goes through the same gate.
    assert_eq!(
        stored_service_in(&directory, Some(service("ftp://nas.example/"))),
        None
    );
    assert!(
        load_from(
            &directory,
            Some(service("ftp://nas.example/")),
            Some("t".repeat(32))
        )
        .is_err()
    );

    // A usable one passes both ways.
    write_public_config(&directory, &service("https://nas.example/")).expect("rewrite");
    assert_eq!(
        stored_service_in(&directory, None).map(|value| value.to_string()),
        Some("https://nas.example/".to_owned())
    );
    assert_eq!(
        load_from(&directory, None, Some("t".repeat(32)))
            .expect("a usable configuration loads")
            .service
            .as_str(),
        "https://nas.example/"
    );
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// RD-1190-22: `--service` at `run` used to warn about plain http and send the token anyway.
#[test]
fn an_explicit_plain_http_service_is_refused_at_start() {
    let directory = scratch("explicit-http");
    let error = load_from(
        &directory,
        Some(service("http://192.168.0.5:8710")),
        Some("t".repeat(32)),
    )
    .err()
    .expect("plain http off this machine is refused");
    assert!(
        format!("{error:#}").contains("--allow-insecure-service"),
        "{error:#}"
    );
    for address in ["http://127.0.0.1:8710", "https://192.168.0.5:8710"] {
        load_from(&directory, Some(service(address)), Some("t".repeat(32)))
            .unwrap_or_else(|error| panic!("{address} should be accepted: {error:#}"));
    }
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// RD-1190-22: the fallback file is the token in plain text; only its owner may read it, also
/// when an earlier, wider file was already there.
#[cfg(unix)]
#[test]
fn the_fallback_token_file_is_private() {
    use std::os::unix::fs::PermissionsExt;

    let directory = scratch("fallback-mode");
    let path = directory.join("capture.token");
    std::fs::write(&path, "an-older-token").expect("write the old token");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("widen it");
    store_token(&directory, &"n".repeat(32), |_| {
        Err(anyhow::anyhow!("no secret service on this host"))
    })
    .expect("the Unix fallback writes the file");
    let mode = std::fs::metadata(&path)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// *About rDownloader* opens Settings > About rDownloader of the paired app, under its base path
/// with or without the closing slash, and on the address *Open rDownloader* opens (RD-1260-08).
#[test]
fn the_about_page_is_the_apps_settings_about_page_under_its_base_path() {
    let about = |address: &str| about_page(&service(address)).map(String::from);
    assert_eq!(
        about("http://127.0.0.1:8710").as_deref(),
        Some("http://127.0.0.1:8710/settings/about")
    );
    assert_eq!(
        about("https://nas.local/rd/").as_deref(),
        Some("https://nas.local/rd/settings/about")
    );
    assert_eq!(
        about("https://nas.local/rd").as_deref(),
        Some("https://nas.local/rd/settings/about")
    );
    assert_eq!(
        about("https://nas.local/rd/?tab=x#y").as_deref(),
        Some("https://nas.local/rd/settings/about"),
        "a query or fragment of the stored address is not carried over"
    );
}
