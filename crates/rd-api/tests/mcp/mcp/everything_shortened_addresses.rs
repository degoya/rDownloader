//! RD-1650-28 over MCP: a download address is told as the routes behind the tool tell it, short
//! for a token without `api:queue` and whole for one with it.

use serde_json::json;

use super::{CONFIG_BEARER, INTAKE_BEARER, QUEUE_BEARER, envelope, handshake, installation_parts};
use crate::common;

/// Stands in every part of an address the short form leaves out.
const PART: &str = "rd1650overmcp";

#[tokio::test]
async fn a_tool_answers_a_reading_token_the_short_form() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let address = format!("https://files.example.test/{PART}/Movie.mkv?part={PART}");
    let request = json!({ "url": address, "paused": true });
    let (uri, bearer) = ("/api/v1/downloads", common::API_BEARER);
    let (status, added) = common::post_with_bearer(&router, uri, bearer, request).await;
    assert!(status.is_success(), "{added}");
    let id = added["id"].as_str().expect("id").to_owned();
    let package = added["package_id"].as_str().expect("id").to_owned();
    let completed = rd_core::PackageState::Completed;
    database
        .set_package_state(package.parse().expect("id"), completed, None, None, None)
        .await
        .expect("finished");

    for (tool, arguments) in [
        ("get_download", json!({ "id": id })),
        ("list_download_history", json!({})),
    ] {
        for bearer in [
            common::READ_BEARER,
            INTAKE_BEARER,
            CONFIG_BEARER,
            QUEUE_BEARER,
        ] {
            let session = handshake(&router, bearer).await;
            let answer = envelope(&router, bearer, &session, tool, &arguments).await;
            let answer = answer.to_string();
            let whole = bearer == QUEUE_BEARER;
            assert_eq!(answer.contains(PART), whole, "{tool} {bearer}: {answer}");
            assert!(
                whole || answer.contains("https://files.example.test/Movie.mkv"),
                "{tool} {bearer}: {answer}"
            );
        }
    }

    // The search reads the form that is answered.
    for (term, short) in [(PART, false), ("files.example.test", true)] {
        for bearer in [common::READ_BEARER, QUEUE_BEARER] {
            let session = handshake(&router, bearer).await;
            let arguments = json!({ "query": term });
            let tool = "list_download_history";
            let answer = envelope(&router, bearer, &session, tool, &arguments).await;
            let found = answer.to_string().contains("Movie.mkv");
            assert_eq!(found, short || bearer == QUEUE_BEARER, "{term}: {answer}");
        }
    }
}

/// A name that is only a piece of the address is told as the host, and a filter by name finds
/// what the caller is told.
#[tokio::test]
async fn a_tool_names_the_host_when_a_name_is_a_piece_of_the_address() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _database) = installation_parts(directory.path()).await;
    let address = format!("https://files.example.test/get/{PART}");
    let request = json!({ "url": address, "file_name": PART, "paused": true });
    let (uri, bearer) = ("/api/v1/downloads", common::API_BEARER);
    let (status, added) = common::post_with_bearer(&router, uri, bearer, request).await;
    assert!(status.is_success(), "{added}");
    for (tool, arguments, filtered) in [
        ("list_downloads", json!({}), false),
        ("list_packages", json!({}), false),
        ("list_downloads", json!({ "name_contains": PART }), true),
        ("search_queue", json!({ "q": PART }), true),
    ] {
        for bearer in [common::READ_BEARER, QUEUE_BEARER] {
            let session = handshake(&router, bearer).await;
            let answer = envelope(&router, bearer, &session, tool, &arguments).await;
            let answer = answer.to_string();
            let whole = bearer == QUEUE_BEARER;
            assert_eq!(answer.contains(PART), whole, "{tool} {bearer}: {answer}");
            let host = answer.contains("files.example.test");
            assert!(whole || host != filtered, "{tool} {bearer}: {answer}");
        }
    }
}
