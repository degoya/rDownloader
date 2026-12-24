//! RD-1650-15: an answer that says nothing about a file is no word that it is gone.

use std::sync::Arc;

use rd_plugin_api::test_support::{account_client, account_request, json_response};
use rd_plugin_api::{CheckRequest, Resolver, ResolverHost};
use rd_plugin_types::{FailureKind, LinkStatus};

use super::super::NitroflareResolver;
use super::{FILE_URL, MockHost, file_info_response};

/// Checks two links against one answer and returns their states.
async fn states_after(status: u16, body: &str) -> Vec<LinkStatus> {
    let host = MockHost::new(
        json_response(status, "https://nitroflare.com/api/v2/getFileInfo", body),
        false,
    );
    let resolver = NitroflareResolver::new(host as Arc<dyn ResolverHost>);
    resolver
        .check(CheckRequest {
            urls: ["ABCDEFGHIJ", "KLMNOPQRST"]
                .iter()
                .map(|id| {
                    format!("https://nitroflare.com/view/{id}")
                        .parse()
                        .expect("URL")
                })
                .collect(),
            client: account_client(),
        })
        .await
        .expect("an unclear answer fails no check")
        .into_iter()
        .map(|result| result.status)
        .collect()
}

#[tokio::test]
async fn an_unclear_answer_is_unknown_and_never_offline() {
    for (status, body) in [
        (200, r#"{"result":{"files":[]}}"#),
        (200, r#"{"result":{"files":{}}}"#),
        (200, r#"{"result":{}}"#),
        (200, "{}"),
        (200, "<html><title>Login</title></html>"),
        (200, r#"{"message":"File doesn't exist","code":4}"#),
        (200, r#"{"message":"Captcha required","code":12}"#),
        (404, "<html>not found</html>"),
        (429, "slow down"),
        (503, ""),
    ] {
        assert_eq!(
            states_after(status, body).await,
            [LinkStatus::Unknown; 2],
            "{status} {body}"
        );
    }
}

/// One link the answer leaves out or garbles costs the others nothing.
#[tokio::test]
async fn an_unclear_entry_is_unknown_for_its_own_link_only() {
    for other in [
        "",
        r#","KLMNOPQRST":{"status":"maintenance"}"#,
        r#","KLMNOPQRST":{"name":"b.rar"}"#,
        r#","KLMNOPQRST":{"status":3}"#,
        r#","KLMNOPQRST":null"#,
    ] {
        let body =
            format!(r#"{{"result":{{"files":{{"ABCDEFGHIJ":{{"status":"offline"}}{other}}}}}}}"#);
        assert_eq!(
            states_after(200, &body).await,
            [LinkStatus::Offline, LinkStatus::Unknown],
            "{body}"
        );
    }
}

/// The download asks the same question first, and gives up on the file only for a clear answer.
#[tokio::test]
async fn a_download_is_not_offline_after_an_unclear_answer() {
    for body in [
        r#"{"result":{"files":[]}}"#,
        r#"{"result":{"files":{"ABCDEFGHIJ":{"status":"maintenance"}}}}"#,
        "{}",
    ] {
        let host = MockHost::new(file_info_response(body), true);
        let resolver = NitroflareResolver::new(host as Arc<dyn ResolverHost>);
        let failure = resolver
            .resolve(account_request(FILE_URL))
            .await
            .expect_err("no download");
        assert_eq!(
            failure.category,
            FailureKind::Transient {
                retry_after_seconds: None
            },
            "{body}"
        );
        assert_eq!(
            failure.code.as_deref(),
            Some("nitroflare.invalid_response"),
            "{body}"
        );
    }
}
