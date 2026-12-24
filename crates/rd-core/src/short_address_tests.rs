use url::Url;

use super::{may_hold_address, shorten_address, shorten_addresses};

const SECRET: &str = "rd1650secret";

/// `text` shortened, or as it came.
fn told(text: &str, file_name: Option<&str>) -> String {
    let short = shorten_addresses(text, file_name).unwrap_or_else(|| text.to_owned());
    // Twice says the same, with the row's name and without it.
    assert_eq!(shorten_addresses(&short, file_name), None, "{short}");
    assert_eq!(shorten_addresses(&short, None), None, "{short}");
    assert!(!short.contains(SECRET), "{text} -> {short}");
    short
}

#[test]
fn an_address_keeps_scheme_host_port_and_file_name() {
    for (address, expected) in [
        (
            "https://files.example.test/rd1650secret/Movie%20One.mkv?token=rd1650secret#rd1650secret",
            "https://files.example.test/Movie%20One.mkv",
        ),
        (
            "ftp://user:rd1650secret@files.example.test:2121/pub/Movie.r00",
            "ftp://files.example.test:2121/Movie.r00",
        ),
        (
            "https://files.example.test/get/Movie.mkv;jsessionid=rd1650secret",
            "https://files.example.test/Movie.mkv",
        ),
        (
            "https://files.example.test/rd1650secret/Movie.part1.rar.html",
            "https://files.example.test/Movie.part1.rar.html",
        ),
        (
            "s3://bucket/rd1650secret/Backup.tar",
            "s3://bucket/Backup.tar",
        ),
        ("file:///home/rd1650secret/Movie.nzb", "file:///Movie.nzb"),
    ] {
        assert_eq!(told(address, None), expected);
        let parsed = Url::parse(address).expect("an address");
        assert_eq!(shorten_address(&parsed, None), expected);
    }
}

#[test]
fn a_last_segment_that_is_no_file_name_gives_way_to_the_row_s_own() {
    for address in [
        "https://hoster.example.test/file/rd1650secret",
        "https://hoster.example.test/rd1650secret.html",
        "https://hoster.example.test/dl/rd1650secret.1766500000",
        "https://hoster.example.test/dl/rd1650secret.a1b2c3d4",
        "https://hoster.example.test/dl/a.b.rd1650secretrd1650secret",
        "https://hoster.example.test/dl/x%3Ftoken%3Drd1650secret.mkv",
        "https://hoster.example.test/dl/rd1650secret%2Fa.mkv",
        "https://hoster.example.test/watch?v=rd1650secret",
    ] {
        assert_eq!(told(address, None), "https://hoster.example.test/");
        assert_eq!(
            told(address, Some("Movie One.mkv")),
            "https://hoster.example.test/Movie%20One.mkv"
        );
        // A row that is named after the address has no name of its own yet.
        assert_eq!(
            told(address, Some("rd1650secret")),
            "https://hoster.example.test/"
        );
    }
}

#[test]
fn a_magnet_link_keeps_its_display_name_alone() {
    let hash = "xt=urn:btih:rd1650secret";
    for (magnet, expected) in [
        (
            format!("magnet:?{hash}&dn=Movie%20One&tr=https%3A%2F%2Ft.test%2Frd1650secret"),
            "magnet:?dn=Movie%20One",
        ),
        (
            format!("MAGNET:?dn=Movie&{hash}#rd1650secret"),
            "magnet:?dn=Movie",
        ),
        (format!("magnet:?{hash}"), "magnet:"),
    ] {
        assert_eq!(told(&magnet, Some("Movie.mkv")), expected);
    }
}

#[test]
fn what_is_no_address_or_only_a_host_stays() {
    for text in [
        "https://files.example.test",
        "https://Files.Example.test/",
        "https://files.example.test/Movie.mkv",
        "/srv/downloads/Movie.mkv",
        r"C:\Downloads\Movie.mkv",
        "Movie: the return",
        "://",
        "",
    ] {
        assert_eq!(shorten_addresses(text, Some("Other.mkv")), None, "{text}");
    }
    assert!(!may_hold_address("C:/Downloads/Movie.mkv"));
    assert!(may_hold_address("a Magnet:?xt=1"));
}

#[test]
fn an_address_that_does_not_parse_keeps_its_scheme() {
    assert_eq!(told("https://user:rd1650secret@/x", None), "https://");
    assert_eq!(told("https://[rd1650secret/x", None), "https://");
    assert_eq!(told("vault://[redacted]", None), "vault://");
}

#[test]
fn an_address_in_prose_or_a_list_is_shortened_where_it_stands() {
    for (text, expected) in [
        (
            "GET https://h.test/a/rd1650secret?key=rd1650secret: 404, then (https://i.test/x.rar?s=rd1650secret).",
            "GET https://h.test/: 404, then (https://i.test/x.rar).",
        ),
        (
            "could not open 'https://h.test/rd1650secret' twice",
            "could not open 'https://h.test/' twice",
        ),
        (
            "see https://h.test/it's/rd1650secret|rd1650secret now",
            "see https://h.test/ now",
        ),
        (
            "https://h.test/a.rar?k=rd1650secret magnet:?xt=rd1650secret&dn=B",
            "https://h.test/a.rar magnet:?dn=B",
        ),
        ("url:https://h.test/rd1650secret", "url:https://h.test/"),
        (
            r#"{"at":"https://h.test/?k=rd1650secret"}"#,
            r#"{"at":"https://h.test/"}"#,
        ),
    ] {
        // The row's name belongs to a text that is the address, not to one that quotes it.
        assert_eq!(told(text, Some("Movie.mkv")), expected);
    }
}

#[test]
fn an_encoded_or_escaped_address_is_shortened_in_its_spelling() {
    for (text, expected) in [
        (
            "refused: https%3A%2F%2Fh.test%2Frd1650secret%2Fa.rar%3Fk%3Drd1650secret now",
            "refused: https%3A%2F%2Fh.test%2Fa.rar now",
        ),
        (
            "next=https%3a%2f%2fh.test%2frd1650secret",
            "next=https%3A%2F%2Fh.test%2F",
        ),
        (
            "https%253A%252F%252Fh.test%252Frd1650secret",
            "https%253A%252F%252Fh.test%252F",
        ),
        (
            r#"answer {"to":"https:\/\/h.test\/rd1650secret\/a.rar?k=rd1650secret"}"#,
            r#"answer {"to":"https:\/\/h.test\/a.rar"}"#,
        ),
        (
            r#"answer {"to":"https:\u002F\u002Fh.test\u002Frd1650secret"}"#,
            r#"answer {"to":"https:\/\/h.test\/"}"#,
        ),
        (
            "magnet%3A%3Fxt%3Drd1650secret%26dn%3DB",
            "magnet%3A%3Fdn%3DB",
        ),
    ] {
        assert!(may_hold_address(text), "{text}");
        assert_eq!(told(text, None), expected);
    }
    let kept = "https%3a%2f%2fh.test%2fa.rar";
    assert_eq!(shorten_addresses(kept, None), None);
}
