//! `{{basic}}`: the login one invocation was granted, as an HTTP Basic credential (RD-1650-10).
//!
//! It is to `{{secret}}` what `{{basic:<reference>}}` is to `{{secret:<reference>}}`. A storage
//! destination has no provider account behind it, so it cannot name a reference; and it cannot
//! build the pair itself, because it holds no half of it that is secret. The host fills the
//! marker with the invocation's one granted secret and the user name stored beside it, through
//! the same [`basic_credential`] every other Basic pair is built by.
//!
//! It is narrower than the other markers: a Basic pair belongs in `Authorization` and nowhere
//! else, so a request that carries the marker in the query, in another header or in a template
//! body is refused before anything is sent. In an address it is no marker at all, and a body
//! that is content — a file on its way to the destination — is sent as the bytes it is.
//! Where the request may go is the invocation's own reach, as for `{{secret}}`.

use rd_core::Failure;
use rd_plugin_api::{HostHttpRequest, HostRequestValue};

use super::{basic_credential, secret_missing, secret_target_not_allowed, template_body};
use crate::native::references::Secrets;

const GRANTED_BASIC_MARKER: &str = "{{basic}}";

fn carries(value: &HostRequestValue) -> bool {
    value.value_template.contains(GRANTED_BASIC_MARKER)
}

/// Whether the marker appears anywhere the host reads templates.
pub(in crate::native) fn has_granted_basic_marker(request: &HostHttpRequest) -> bool {
    request.query.iter().chain(&request.headers).any(carries)
        || template_body(request).is_some_and(|body| body.contains(GRANTED_BASIC_MARKER))
}

/// Fills the marker in the `Authorization` header and answers the pair it was filled with, for
/// the log redaction; `None` when the request carries no marker.
///
/// Both halves have to be there: a login without a user name is refused rather than sent as
/// half of one, and so is a user name with a colon ([`basic_credential`]).
pub(in crate::native) fn expand_granted_basic(
    request: &mut HostHttpRequest,
    secrets: &Secrets,
    username: Option<&str>,
) -> Result<Option<String>, Failure> {
    if !has_granted_basic_marker(request) {
        return Ok(None);
    }
    let elsewhere = request.query.iter().any(carries)
        || request
            .headers
            .iter()
            .any(|header| !header.name.eq_ignore_ascii_case("authorization") && carries(header))
        || template_body(request).is_some_and(|body| body.contains(GRANTED_BASIC_MARKER));
    if elsewhere {
        return Err(secret_target_not_allowed());
    }
    let secret = secrets.granted().ok_or_else(secret_missing)?;
    let pair = basic_credential(secret, username, false)?;
    for header in &mut request.headers {
        header.value_template = header.value_template.replace(GRANTED_BASIC_MARKER, &pair);
    }
    Ok(Some(pair))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::references::single_for_tests;

    const SECRET: &str = "s3cret-4711";
    /// base64 of `me:s3cret-4711`.
    const PAIR: &str = "bWU6czNjcmV0LTQ3MTE=";

    fn value(name: &str, template: &str) -> HostRequestValue {
        HostRequestValue {
            name: name.to_owned(),
            value_template: template.to_owned(),
        }
    }

    fn request(method: &str, headers: Vec<HostRequestValue>, body: &str) -> HostHttpRequest {
        HostHttpRequest {
            method: method.to_owned(),
            url: "https://cloud.example/dav/a.bin".parse().expect("url"),
            query: Vec::new(),
            headers,
            body: body.as_bytes().to_vec(),
            authority: rd_plugin_api::RequestAuthority::Manifest,
            write_methods: true,
            granted_secret: Some("vault://1".to_owned()),
        }
    }

    fn expand(
        request: &mut HostHttpRequest,
        secret: Option<&str>,
        username: Option<&str>,
    ) -> Result<Option<String>, Failure> {
        let secrets = single_for_tests(request, secret);
        expand_granted_basic(request, &secrets, username)
    }

    #[test]
    fn the_authorization_header_gets_the_pair_and_a_file_keeps_its_bytes() {
        let content = "notes {{basic}} {{secret}}";
        let mut put = request(
            "PUT",
            vec![value("authorization", "Basic {{basic}}")],
            content,
        );
        let pair = expand(&mut put, Some(SECRET), Some("me")).expect("expanded");
        assert_eq!(pair.as_deref(), Some(PAIR));
        assert_eq!(put.headers[0].value_template, format!("Basic {PAIR}"));
        assert_eq!(put.body, content.as_bytes());
    }

    #[test]
    fn any_other_place_is_refused() {
        let form = value("Content-Type", "application/x-www-form-urlencoded");
        let mut in_query = request("GET", Vec::new(), "");
        in_query.query = vec![value("login", "{{basic}}")];
        let cases = [
            in_query,
            request("GET", vec![value("X-Requested-With", "{{basic}}")], ""),
            request("GET", vec![value("User-Agent", "{{basic}}")], ""),
            request("POST", vec![form], "login={{basic}}"),
        ];
        for mut case in cases {
            let failure =
                expand(&mut case, Some(SECRET), Some("me")).expect_err("refused before sending");
            assert_eq!(
                failure.code.as_deref(),
                Some("plugin.secret_target_not_allowed")
            );
            let left = format!("{case:?} {failure:?}");
            assert!(!left.contains(SECRET) && !left.contains(PAIR), "{left}");
        }
    }

    #[test]
    fn half_a_login_is_refused_and_named_by_its_code_alone() {
        for (secret, username, code) in [
            (None, Some("me"), "plugin.secret_missing"),
            (Some(SECRET), None, "plugin.username_missing"),
            (Some(SECRET), Some(""), "plugin.username_missing"),
            (Some(SECRET), Some("a:b"), "plugin.basic_username_invalid"),
        ] {
            let mut put = request("PUT", vec![value("Authorization", "Basic {{basic}}")], "");
            let failure = expand(&mut put, secret, username).expect_err("refused");
            assert_eq!(failure.code.as_deref(), Some(code));
            assert!(!format!("{failure:?} {put:?}").contains(SECRET));
        }
    }

    #[test]
    fn a_request_without_the_marker_is_left_alone() {
        let mut plain = request(
            "GET",
            vec![value("Authorization", "Basic {{basic:seedr_password}}")],
            "",
        );
        assert!(!has_granted_basic_marker(&plain));
        assert_eq!(
            expand(&mut plain, Some(SECRET), Some("me")).expect("untouched"),
            None
        );
        assert_eq!(
            plain.headers[0].value_template,
            "Basic {{basic:seedr_password}}"
        );
    }
}
