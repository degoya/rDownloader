use plugin_common::failure::{ApiFailure, ErrorKind};
use serde_json::{Map, Value};

use super::{file_address, hosters, parse_answer, traffic_left};

fn fields(body: &str) -> Map<String, Value> {
    parse_answer(200, None, body.as_bytes()).expect("an answer")
}

fn refusal(status: u16, body: &str) -> ApiFailure {
    parse_answer(status, None, body.as_bytes()).expect_err("a refusal")
}

/// The seven documented errors, each under HTTP 200 as the description writes them, the third
/// with its spelling.
#[test]
fn every_documented_code_has_its_own_failure() {
    for (body, kind, code) in [
        (
            r#"{"code":400,"message":"Invalid parameters"}"#,
            ErrorKind::Permanent,
            "premiumto.invalid_request",
        ),
        (
            r#"{"code":401,"message":"Invalid API authentication"}"#,
            ErrorKind::AccountInvalid,
            "premiumto.bad_credentials",
        ),
        (
            r#"{"code":402,"message":"Filehost is not supported"}"#,
            ErrorKind::Unsupported,
            "premiumto.host_unsupported",
        ),
        (
            r#"{"code":403,"message":"Not enough traffic"}"#,
            ErrorKind::RateLimited(Some(3600)),
            "premiumto.traffic_exhausted",
        ),
        (
            r#"{"code":404,"message":"File not found"}"#,
            ErrorKind::Offline,
            "premiumto.file_offline",
        ),
        (
            r#"{"code":429,"message":"Too many open connections"}"#,
            ErrorKind::RateLimited(Some(60)),
            "premiumto.too_many_connections",
        ),
        (
            r#"{"code":500,"message":"Currently no available premium acccount for this filehost"}"#,
            ErrorKind::Transient(Some(300)),
            "premiumto.host_unavailable",
        ),
    ] {
        let failure = refusal(200, body);
        assert_eq!(failure.kind, kind, "{body}");
        assert_eq!(failure.code, code, "{body}");
        // The same code as text, and under a status that says something else.
        let quoted = body
            .replace("\"code\":", "\"code\":\"")
            .replace(",\"message\"", "\",\"message\"");
        assert_eq!(refusal(200, &quoted), failure, "{quoted}");
        assert_eq!(refusal(503, body), failure, "{body}");
    }
}

#[test]
fn an_unknown_code_is_named_and_its_sentence_is_not_repeated() {
    let failure = refusal(200, r#"{"code":418,"message":"apikey=abc is a teapot"}"#);
    assert_eq!(failure.code, "premiumto.api_error");
    assert_eq!(failure.param("api_code"), Some("418"));
    assert!(!failure.message.contains("abc"));
    assert!(
        failure
            .params
            .iter()
            .all(|(_, value)| !value.contains("abc"))
    );
}

#[test]
fn without_a_code_the_http_status_decides() {
    for (status, code) in [
        (401, "premiumto.bad_credentials"),
        (429, "premiumto.rate_limited"),
        (502, "premiumto.server_error"),
        (418, "premiumto.http_error"),
    ] {
        assert_eq!(refusal(status, "<html>").code, code, "{status}");
    }
    let failure = parse_answer(429, Some(17), b"").expect_err("a refusal");
    assert_eq!(failure.kind, ErrorKind::RateLimited(Some(17)));
}

#[test]
fn an_answer_that_is_not_the_document_is_an_invalid_response() {
    for body in [
        "",
        "<html>",
        "null",
        "[]",
        "200",
        r#""ok""#,
        "{\"code\":200,",
    ] {
        let failure = refusal(200, body);
        assert_eq!(failure.code, "premiumto.invalid_response", "{body}");
        assert_eq!(failure.kind, ErrorKind::Transient(None), "{body}");
    }
}

#[test]
fn traffic_is_read_as_bytes_from_numbers_and_from_text() {
    for (body, bytes) in [
        (r#"{"code":200,"traffic":1234,"specialtraffic":1234}"#, 2468),
        (
            r#"{"code":"200","traffic":"1234","specialtraffic":" 6 "}"#,
            1240,
        ),
        (r#"{"traffic":12.9,"specialtraffic":"0.5"}"#, 12),
        (r#"{"code":200,"traffic":-5,"specialtraffic":3}"#, 3),
        (r#"{"code":200,"traffic":7}"#, 7),
        // 250 GiB and 10 GiB, an account as it may be.
        (
            r#"{"code":200,"traffic":268435456000,"specialtraffic":10737418240}"#,
            260 * 1024 * 1024 * 1024,
        ),
        (r#"{"code":200,"traffic":null,"specialtraffic":7}"#, 7),
        (r#"{"code":200,"traffic":0,"specialtraffic":0}"#, 0),
    ] {
        assert_eq!(traffic_left(&fields(body)), Ok(bytes), "{body}");
    }
    // No overflow, whatever is sent.
    assert_eq!(
        traffic_left(&fields(r#"{"traffic":1e300,"specialtraffic":1e300}"#)),
        Ok(u64::MAX - 1)
    );
}

#[test]
fn an_answer_without_traffic_is_not_an_empty_account() {
    for body in [
        r#"{"code":200}"#,
        r#"{"code":200,"traffic":"lots","specialtraffic":[]}"#,
        r#"{"code":200,"traffic":"NaN"}"#,
    ] {
        let failure = traffic_left(&fields(body)).expect_err("no traffic");
        assert_eq!(failure.code, "premiumto.invalid_response", "{body}");
    }
}

#[test]
fn hosters_are_lower_case_sorted_and_unique() {
    // The documented example.
    assert_eq!(
        hosters(&fields(
            r#"{"code":200,"hosts":["uploaded.net","filer.net","oboom.com","1fichier.com","rapidgator.net","datei.to","alfafile.net"]}"#
        )),
        Ok([
            "1fichier.com",
            "alfafile.net",
            "datei.to",
            "filer.net",
            "oboom.com",
            "rapidgator.net",
            "uploaded.net"
        ]
        .map(str::to_owned)
        .to_vec())
    );
    assert_eq!(
        hosters(&fields(
            r#"{"hosts":[" Rapidgator.NET ","www.rapidgator.net","",7,null,"nohost","a.b/c"]}"#
        )),
        Ok(vec!["rapidgator.net".to_owned()])
    );
    assert_eq!(hosters(&fields(r#"{"hosts":[]}"#)), Ok(Vec::new()));
}

#[test]
fn an_answer_without_the_list_is_not_an_empty_catalogue() {
    for body in [r#"{"code":200}"#, r#"{"code":200,"hosts":"filer.net"}"#] {
        let failure = hosters(&fields(body)).expect_err("no list");
        assert_eq!(failure.code, "premiumto.invalid_response", "{body}");
    }
}

/// Whatever the link holds, the address has one parameter, and it reads back as the link.
#[test]
fn the_link_is_one_encoded_parameter() {
    for link in [
        "https://uploaded.net/file/abc",
        "https://a.test/f?x=1&userid=2&apikey=3",
        "https://a.test/f#key",
        "https://a.test/a+b",
        "https://a.test/100%25%20done%",
        "https://a.test/two words",
        "https://a.test/gr\u{fc}\u{df}e/\u{65e5}\u{672c}.rar",
        "https://a.test/\"<>'\\",
    ] {
        let address = file_address(link);
        let parsed: url::Url = address.parse().expect("an address");
        assert_eq!(parsed.scheme(), "https");
        assert_eq!(parsed.host_str(), Some("api.premium.to"));
        assert_eq!(parsed.path(), "/api/2/getfile.php");
        assert_eq!(parsed.fragment(), None, "{address}");
        assert_eq!(parsed.as_str(), address, "nothing is left to encode");
        let pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
        assert_eq!(pairs, vec![("link".to_owned(), link.to_owned())]);
    }
    assert_eq!(
        file_address("https://a.test/a+b c&d#e%20\u{fc}"),
        "https://api.premium.to/api/2/getfile.php?link=https%3A%2F%2Fa.test%2Fa%2Bb%20c%26d%23e%2520%C3%BC"
    );
}
