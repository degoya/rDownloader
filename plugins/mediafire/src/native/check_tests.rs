//! `check` on the scripted host: the batch, its mapping, and its refusals.

use std::sync::Arc;

use rd_plugin_api::{CheckRequest, ClientIdentity, Resolver};
use rd_plugin_types::LinkStatus;

use super::{
    API_ERROR_261, GET_INFO, GET_INFO_BATCH, GET_INFO_INVALID, GET_INFO_MISSING, MockHost, json,
    resolver,
};

fn check_request(urls: &[&str]) -> CheckRequest {
    CheckRequest {
        urls: urls.iter().map(|url| url.parse().expect("URL")).collect(),
        client: ClientIdentity {
            account_id: None,
            proxy_profile_id: None,
            tls_revision: 0,
        },
    }
}

/// `count` file links, the index padded to a key's length.
fn numbered(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("https://www.mediafire.com/file/{index:0>15}"))
        .collect()
}

async fn states_after(host: &Arc<MockHost>, urls: &[String]) -> Vec<LinkStatus> {
    let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
    resolver(host)
        .check(check_request(&urls))
        .await
        .expect("an unclear answer fails no check")
        .into_iter()
        .map(|result| result.status)
        .collect()
}

fn keys_sent(host: &MockHost, index: usize) -> Vec<String> {
    host.requests()[index]
        .query
        .iter()
        .find(|item| item.name == "quick_key")
        .map(|item| item.value_template.split(',').map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The measured batch answer: one key found, one skipped; plus a link that is no key at all.
#[tokio::test]
async fn a_batch_maps_found_skipped_and_unparsable_links() {
    let host = MockHost::answering(vec![json(200, GET_INFO_BATCH)]);
    let results = resolver(&host)
        .check(check_request(&[
            "https://www.mediafire.com/file/ipnyzofjcwri357/test-10mb.bin/file",
            "https://www.mediafire.com/?uz9u9zqa0tlk6z7",
            "https://www.mediafire.com/folder/rww7bhhi0yc1l",
        ]))
        .await
        .expect("checked");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].status, LinkStatus::Online);
    assert_eq!(results[0].file_name.as_deref(), Some("test-10mb.bin"));
    assert_eq!(
        results[0].size.map(rd_plugin_types::ByteCount::get),
        Some(10_485_760)
    );
    assert_eq!(results[1].status, LinkStatus::Offline);
    assert_eq!(results[1].file_name, None);
    assert_eq!(results[2].status, LinkStatus::Unknown);

    let requests = host.requests();
    assert_eq!(requests.len(), 1, "one call for the whole batch");
    assert_eq!(
        keys_sent(&host, 0),
        vec!["ipnyzofjcwri357".to_owned(), "uz9u9zqa0tlk6z7".to_owned()],
        "the folder link sends no key"
    );
}

/// The API's own limit is 500 keys, this plugin's 100; a check of more is split. Nothing in
/// these answers names a key, so nothing is known about one.
#[tokio::test]
async fn more_than_a_hundred_keys_are_split_into_calls_of_a_hundred() {
    let urls = numbered(150);
    let empty = br#"{"response":{"action":"file/get_info","file_infos":[],"result":"Success"}}"#;
    let host = MockHost::answering(vec![json(200, empty), json(200, empty)]);
    let states = states_after(&host, &urls).await;
    assert_eq!(states, vec![LinkStatus::Unknown; 150]);
    assert_eq!(keys_sent(&host, 0).len(), 100);
    assert_eq!(keys_sent(&host, 1).len(), 50);
}

/// 110 for the one key that was asked about is the hoster's word that the file is gone.
#[tokio::test]
async fn one_key_refused_with_110_is_offline() {
    let host = MockHost::answering(vec![json(404, GET_INFO_INVALID)]);
    assert_eq!(
        states_after(&host, &numbered(1)).await,
        [LinkStatus::Offline]
    );
    assert_eq!(host.requests().len(), 1);
}

/// 110 for a whole batch names no key, so each key is asked about by itself.
#[tokio::test]
async fn a_batch_refused_with_110_is_asked_key_by_key() {
    let host = MockHost::answering(vec![
        json(404, GET_INFO_INVALID),
        json(404, GET_INFO_INVALID),
        json(200, GET_INFO),
        json(400, GET_INFO_MISSING),
        json(404, GET_INFO_INVALID),
    ]);
    let urls = [
        "https://www.mediafire.com/file/000000000000001",
        super::FILE_URL,
        "https://www.mediafire.com/file/000000000000003",
        "https://www.mediafire.com/file/000000000000004",
    ]
    .map(str::to_owned);
    assert_eq!(
        states_after(&host, &urls).await,
        [
            LinkStatus::Offline,
            LinkStatus::Online,
            LinkStatus::Unknown,
            LinkStatus::Offline
        ]
    );
    assert_eq!(keys_sent(&host, 0).len(), 4);
    assert_eq!(keys_sent(&host, 4), ["000000000000004"]);
}

/// The single questions have an end: 25 a check, the rest stays unknown.
#[tokio::test]
async fn at_most_twenty_five_keys_are_asked_about_one_by_one() {
    let host = MockHost::answering(vec![json(404, GET_INFO_INVALID); 40]);
    let states = states_after(&host, &numbered(30)).await;
    assert_eq!(states[..25], [LinkStatus::Offline; 25]);
    assert_eq!(states[25..], [LinkStatus::Unknown; 5]);
    assert_eq!(host.requests().len(), 26);
}

/// RD-1650-15: an answer that says nothing about a file is no word that it is gone.
#[tokio::test]
async fn an_unclear_answer_is_unknown_and_never_offline() {
    for (status, body) in [
        (400, GET_INFO_MISSING),
        (
            200,
            br#"{"response":{"action":"file/get_info","result":"Success"}}"#.as_slice(),
        ),
        (200, b"{}".as_slice()),
        (200, b"<html><title>Login</title></html>".as_slice()),
        (404, b"<html>not found</html>".as_slice()),
        (503, b"".as_slice()),
    ] {
        let host = MockHost::answering(vec![json(status, body)]);
        assert_eq!(
            states_after(&host, &numbered(2)).await,
            [LinkStatus::Unknown; 2],
            "{status} {}",
            String::from_utf8_lossy(body)
        );
    }
}

/// A limit is unknown as well, and nothing more is asked after it.
#[tokio::test]
async fn a_rate_limit_is_unknown_and_ends_the_check() {
    for limit in [json(200, API_ERROR_261), json(429, b"slow down")] {
        let host = MockHost::answering(vec![limit.clone(), json(404, GET_INFO_INVALID)]);
        assert_eq!(
            states_after(&host, &numbered(150)).await,
            vec![LinkStatus::Unknown; 150]
        );
        assert_eq!(host.requests().len(), 1);

        // The same among the single questions.
        let host = MockHost::answering(vec![
            json(404, GET_INFO_INVALID),
            json(404, GET_INFO_INVALID),
            limit,
            json(404, GET_INFO_INVALID),
        ]);
        assert_eq!(
            states_after(&host, &numbered(3)).await,
            [
                LinkStatus::Offline,
                LinkStatus::Unknown,
                LinkStatus::Unknown
            ]
        );
        assert_eq!(host.requests().len(), 3);
    }
}

/// A key the answer neither describes nor lists as skipped costs the others nothing.
#[tokio::test]
async fn a_key_the_answer_leaves_out_is_unknown_for_its_own_link_only() {
    for skipped in [
        r#""000000000000001""#,
        r#""000000000000001,000000000000009""#,
        r#"["000000000000001"]"#,
    ] {
        let body = format!(
            r#"{{"response":{{"file_infos":[{{"quickkey":"000000000000000","filename":"a.bin"}}],"skipped":{skipped},"result":"Success"}}}}"#
        );
        let host = MockHost::answering(vec![json(200, body.as_bytes())]);
        assert_eq!(
            states_after(&host, &numbered(3)).await,
            [LinkStatus::Online, LinkStatus::Offline, LinkStatus::Unknown],
            "{skipped}"
        );
    }
}

/// Links that carry no key cost no request.
#[tokio::test]
async fn a_batch_without_a_single_key_makes_no_request() {
    let host = MockHost::answering(Vec::new());
    let results = resolver(&host)
        .check(check_request(&[
            "https://example.com/x",
            "https://www.mediafire.com/",
        ]))
        .await
        .expect("checked");
    assert!(
        results
            .iter()
            .all(|result| result.status == LinkStatus::Unknown)
    );
    assert!(host.requests().is_empty());
}
