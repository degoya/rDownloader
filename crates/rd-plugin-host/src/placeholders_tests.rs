use rd_core::{Failure, FailureKind};

use super::{Expanded, Placeholders};

const KEY: &str = "Ab/c+d 4711=";

/// What `address` reads after a request to `written` that carried `expanded`.
fn read(expanded: Vec<Expanded>, written: &str, address: &str) -> String {
    Placeholders::default()
        .reader(expanded, written)
        .address(address)
}

fn key() -> Vec<Expanded> {
    vec![Expanded::secret(KEY, "{{secret:account_key}}")]
}

#[test]
fn a_value_is_found_however_it_is_written() {
    for spelling in [
        "Ab/c+d 4711=",
        "Ab%2Fc%2Bd%204711%3D",
        "Ab%2fc%2bd+4711%3d",
        "%41%62%2F%63%2B%64%20%34%37%31%31%3D",
        "Ab%252Fc%252Bd%25204711%253D",
        "ab%2Fc%2Bd%204711%3D",
    ] {
        for (before, after) in [
            ("https://api.example/v1/", "/files"),
            ("https://api.example/v1?key=", "&page=2"),
            ("https://api.example/v1#", ""),
            ("https://", ".api.example/v1"),
        ] {
            assert_eq!(
                read(
                    key(),
                    "https://api.example/v1",
                    &format!("{before}{spelling}{after}")
                ),
                format!("{before}{{{{secret:account_key}}}}{after}"),
            );
        }
    }
}

#[test]
fn an_address_without_a_value_comes_back_byte_for_byte() {
    for address in [
        "https://api.example/a%2fb/%C3%A4+c?x=%7B&y=100%#%zz",
        "https://api.example/\u{e4}/%",
        "not an address",
        "",
    ] {
        assert_eq!(read(key(), "", address), address);
        assert_eq!(read(Vec::new(), "", address), address);
    }
}

#[test]
fn a_name_and_a_short_secret_count_only_by_themselves() {
    let max = || vec![Expanded::name("maxi", "{{username}}")];
    let pin = || vec![Expanded::secret("4711", "{{secret}}")];
    for (expanded, address, read_as) in [
        (
            max(),
            "https://a.example/u/maxi/f",
            "https://a.example/u/{{username}}/f",
        ),
        (
            max(),
            "https://a.example/u?n=maxi",
            "https://a.example/u?n={{username}}",
        ),
        (
            max(),
            "https://a.example/maximum.zip",
            "https://a.example/maximum.zip",
        ),
        (
            pin(),
            "https://a.example/?p=4711",
            "https://a.example/?p={{secret}}",
        ),
        (
            pin(),
            "https://a.example/147110",
            "https://a.example/147110",
        ),
        // Too short to say anything about an address.
        (
            vec![Expanded::secret("abc", "{{secret}}")],
            "https://a.example/abc",
            "https://a.example/abc",
        ),
    ] {
        assert_eq!(read(expanded, "", address), read_as);
    }
}

/// The scheme and what the plugin wrote into the address itself are no credential.
#[test]
fn what_the_plugin_wrote_itself_stays() {
    let video = || vec![Expanded::name("video", "{{username}}")];
    let address = "https://a.example/video/1";
    assert_eq!(read(video(), address, address), address);
    assert_eq!(
        read(video(), "https://a.example/login", address),
        "https://a.example/{{username}}/1"
    );
    let https = vec![Expanded::name("https", "{{username}}")];
    assert_eq!(read(https, "", "https://a.example/"), "https://a.example/");
}

/// A secret is named for the rest of the invocation, a name only in its own answer.
#[test]
fn a_later_answer_names_the_secrets_alone() {
    let mut placeholders = Placeholders::default();
    let address = "https://a.example/maxi/top-secret";
    let first = placeholders.reader(
        vec![
            Expanded::secret("top-secret", "{{secret}}"),
            Expanded::name("maxi", "{{username}}"),
        ],
        "",
    );
    assert_eq!(
        first.address(address),
        "https://a.example/{{username}}/{{secret}}"
    );
    assert_eq!(
        placeholders.reader(Vec::new(), "").address(address),
        "https://a.example/maxi/{{secret}}"
    );
}

#[test]
fn overlapping_values_leave_nothing_standing() {
    let expanded = vec![
        Expanded::secret("aaaa-bbbb-cccc", "{{secret:one}}"),
        Expanded::secret("cccc-dddd-eeee", "{{secret:two}}"),
        Expanded::secret("aaaa-bbbb", "{{secret:three}}"),
    ];
    assert_eq!(
        read(expanded, "", "https://a.example/aaaa-bbbb-cccc-dddd-eeee/f"),
        "https://a.example/{{secret:one}}/f"
    );
}

#[test]
fn a_failure_and_the_headers_with_an_address_are_read_alike() {
    let reader = Placeholders::default().reader(key(), "");
    let failure = reader.failure(
        Failure::coded(
            FailureKind::Permanent,
            "plugin.redirect_not_allowed",
            format!("Redirect to https://b.example/?k={KEY} is not allowed"),
        )
        .with_param("target", format!("https://b.example/?k={KEY}")),
    );
    assert_eq!(
        failure.message,
        "Redirect to https://b.example/?k={{secret:account_key}} is not allowed"
    );
    assert_eq!(
        failure.params["target"],
        "https://b.example/?k={{secret:account_key}}"
    );
    assert_eq!(failure.code.as_deref(), Some("plugin.redirect_not_allowed"));

    assert_eq!(
        reader.header("Location", format!("/f?k={KEY}")),
        "/f?k={{secret:account_key}}"
    );
    // Any other header is content, like the body.
    assert_eq!(reader.header("x-key", KEY.to_owned()), KEY);
}

#[test]
fn a_debug_line_names_the_marker_alone() {
    assert_eq!(format!("{:?}", key()), "[{{secret:account_key}}]");
}
