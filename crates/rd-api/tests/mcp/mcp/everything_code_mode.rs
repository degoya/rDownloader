//! RD-1540-07, MCP Code Mode through `/mcp`: a program joins reading tools and answers only its
//! result, reaches nothing that writes, pays every inner call's price like a direct call, ends at
//! its limits with the service answering on, marks third-party text, and `describe_tools` writes
//! the signatures. The sandbox's own limits against a stand-in are `rd-api-mcp`'s unit tests
//! (`code_mode/tests.rs`).

use std::time::{Duration, Instant};

use axum::Router;
use serde_json::{Value, json};

use super::{API_BEARER, READ_BEARER, envelope, handshake, installation_parts, ok};

/// The notice the answer of a tool that quotes third parties ends with.
const UNTRUSTED: &str = "[untrusted content]";

/// Runs `code` with `bearer` and answers the whole JSON-RPC envelope.
async fn run(router: &Router, bearer: &str, session: &str, code: &str) -> Value {
    envelope(
        router,
        bearer,
        session,
        "run_code",
        &json!({ "code": code }),
    )
    .await
}

/// The text blocks of a tool answer.
fn texts(answer: &Value) -> Vec<String> {
    answer["result"]["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block["text"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The parsed first block of an answer.
fn body(answer: &Value) -> Value {
    texts(answer)
        .first()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(Value::Null)
}

/// Two paused downloads in two packages, so the lists have something to count.
async fn two_downloads(router: &Router, session: &str) {
    for name in ["first", "second"] {
        let added = ok(
            router,
            session,
            "add_downloads",
            json!({
                "urls": [format!("https://files.example.invalid/{name}.bin")],
                "package_name": format!("Code Mode {name}"),
                "start_paused": true
            }),
        )
        .await;
        assert_eq!(
            added["created"].as_array().map(Vec::len),
            Some(1),
            "{added}"
        );
    }
}

#[tokio::test]
async fn a_program_answers_exactly_the_sum_and_not_the_lists() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    two_downloads(&router, &session).await;
    let packages = ok(&router, &session, "list_packages", json!({})).await;
    let downloads = ok(&router, &session, "list_downloads", json!({})).await;
    let expected =
        packages["total"].as_u64().expect("total") + downloads["total"].as_u64().expect("total");
    assert_eq!(expected, 4, "{packages} {downloads}");

    let answer = run(
        &router,
        API_BEARER,
        &session,
        "const packages = await rd.call('list_packages', {});\n\
         const downloads = await rd.call('list_downloads', {});\n\
         return packages.total + downloads.total;",
    )
    .await;
    assert!(answer["error"].is_null(), "{answer}");
    assert_ne!(answer["result"]["isError"], true, "{answer}");
    assert_eq!(body(&answer), json!({ "result": expected, "calls": 2 }));
    let whole = answer.to_string();
    assert!(
        !whole.contains("first.bin"),
        "an intermediate list leaked: {whole}"
    );
    assert!(!whole.contains("Code Mode first"), "{whole}");

    // The run and each inner call are audited: the tool, how long, how it ended.
    let records = database
        .query_audit_records(&rd_db::AuditQuery {
            action: Some(rd_core::AuditAction::McpCode),
            limit: 20,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit");
    let step =
        |record: &rd_db::AuditRecord| record.details.get("step").cloned().unwrap_or_default();
    let calls: Vec<_> = records
        .iter()
        .filter(|record| step(record) == "call")
        .collect();
    let runs: Vec<_> = records
        .iter()
        .filter(|record| step(record) == "run")
        .collect();
    assert_eq!(calls.len(), 2, "{records:?}");
    assert_eq!(runs.len(), 1, "{records:?}");
    assert_eq!(runs[0].target_id.as_deref(), Some("run_code"));
    assert_eq!(runs[0].details.get("calls").map(String::as_str), Some("2"));
    assert_eq!(runs[0].via, rd_core::AuditChannel::Mcp);
    let mut tools: Vec<_> = calls
        .iter()
        .filter_map(|record| record.target_id.clone())
        .collect();
    tools.sort();
    assert_eq!(tools, ["list_downloads", "list_packages"]);
    assert!(
        calls
            .iter()
            .all(|record| record.details.contains_key("duration_ms"))
    );
}

#[tokio::test]
async fn a_writing_tool_is_refused_inside_the_program_and_nothing_is_deleted() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    two_downloads(&router, &session).await;
    let packages = ok(&router, &session, "list_packages", json!({})).await;
    let id = packages["items"][0]["id"].as_str().expect("package id");

    let answer = run(
        &router,
        API_BEARER,
        &session,
        &format!(
            "try {{ await rd.call('delete_packages', {{ ids: ['{id}'], force: true }}); return 'deleted'; }}\n\
             catch (e) {{ return [e.code, e.tool]; }}"
        ),
    )
    .await;
    assert_eq!(
        body(&answer)["result"],
        json!(["mcp.code_mode_read_only", "delete_packages"]),
        "{answer}"
    );
    let after = ok(&router, &session, "list_packages", json!({})).await;
    assert_eq!(
        after["total"], packages["total"],
        "nothing was deleted: {after}"
    );

    // A reading tool goes.
    let answer = run(
        &router,
        API_BEARER,
        &session,
        "return (await rd.call('list_packages', {})).total;",
    )
    .await;
    assert_eq!(body(&answer)["result"], packages["total"], "{answer}");
}

#[tokio::test]
async fn a_token_without_a_tool_s_scope_is_refused_inside_as_outside() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, READ_BEARER).await;

    // Directly: the log store costs api:admin.
    let direct = envelope(
        &router,
        READ_BEARER,
        &session,
        "list_log_records",
        &json!({}),
    )
    .await;
    assert_eq!(
        direct["error"]["data"]["code"], "auth.scope_insufficient",
        "{direct}"
    );

    // From a program: the same refusal, with the same code; a tool api:read reaches goes.
    let answer = run(
        &router,
        READ_BEARER,
        &session,
        "const seen = [];\n\
         for (const [tool, args] of [['list_log_records', {}], ['list_configuration', { section: 'accounts' }]]) {\n\
           try { await rd.call(tool, args); seen.push('reached'); } catch (e) { seen.push(e.code); }\n\
         }\n\
         seen.push(typeof (await rd.call('get_status_summary', {})));\n\
         return seen;",
    )
    .await;
    assert_eq!(
        body(&answer)["result"],
        json!([
            "auth.scope_insufficient",
            "auth.scope_insufficient",
            "object"
        ]),
        "{answer}"
    );
}

/// The code and the `limit` parameter of a run that ended at a limit.
fn limit_of(answer: &Value) -> (String, String) {
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let refused = body(answer);
    (
        refused["code"].as_str().unwrap_or_default().to_owned(),
        refused["params"]["limit"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

#[tokio::test]
async fn an_endless_loop_ends_within_ten_seconds_and_the_service_answers_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;

    let started = Instant::now();
    let answer = run(&router, API_BEARER, &session, "while (true) {}").await;
    let took = started.elapsed();
    assert_eq!(
        limit_of(&answer),
        ("mcp.code_mode_limit".to_owned(), "time".to_owned())
    );
    assert!(took <= Duration::from_millis(10_500), "took {took:?}");
    let summary = ok(&router, &session, "get_status_summary", json!({})).await;
    assert!(summary.is_object(), "{summary}");
}

#[tokio::test]
async fn memory_calls_and_the_result_each_end_a_run_at_their_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;

    for (code, limit) in [
        (
            "const kept = [];\nfor (;;) { kept.push(new Array(1000000).fill(kept.length)); }",
            "memory",
        ),
        (
            "for (let i = 0; i < 501; i++) { await rd.call('get_status_summary', {}); }\nreturn 'all';",
            "calls",
        ),
        ("return 'x'.repeat(2 * 1024 * 1024);", "result"),
    ] {
        let answer = run(&router, API_BEARER, &session, code).await;
        assert_eq!(
            limit_of(&answer),
            ("mcp.code_mode_limit".to_owned(), limit.to_owned()),
            "{code}"
        );
    }
    let summary = ok(&router, &session, "get_status_summary", json!({})).await;
    assert!(summary.is_object(), "{summary}");
}

#[tokio::test]
async fn a_program_has_no_way_out_but_rd_call() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let answer = run(
        &router,
        API_BEARER,
        &session,
        "let loaded = 'refused';\n\
         try { await import('fs'); loaded = 'loaded'; } catch (e) {}\n\
         return [typeof fetch, typeof require, typeof process, typeof std, typeof os, loaded];",
    )
    .await;
    assert_eq!(
        body(&answer)["result"],
        json!([
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "refused"
        ]),
        "{answer}"
    );
    let answer = run(
        &router,
        API_BEARER,
        &session,
        "import os from 'os';\nreturn 1;",
    )
    .await;
    assert_eq!(body(&answer)["code"], "mcp.code_mode_error", "{answer}");
}

#[tokio::test]
async fn the_answer_says_so_once_a_program_read_third_party_text() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;

    let marked = run(
        &router,
        API_BEARER,
        &session,
        "return (await rd.call('list_downloads', {})).total;",
    )
    .await;
    let blocks = texts(&marked);
    assert!(
        blocks.last().is_some_and(|text| text.contains(UNTRUSTED)),
        "{marked}"
    );

    let plain = run(
        &router,
        API_BEARER,
        &session,
        "return typeof (await rd.call('get_status_summary', {}));",
    )
    .await;
    assert!(
        texts(&plain).iter().all(|text| !text.contains(UNTRUSTED)),
        "{plain}"
    );
}

#[tokio::test]
async fn describe_tools_answers_typescript_signatures_for_a_keyword() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;

    let described = ok(
        &router,
        &session,
        "describe_tools",
        json!({ "query": "traffic" }),
    )
    .await;
    let tools = described["tools"].as_array().expect("tools");
    assert!(!tools.is_empty(), "{described}");
    let traffic = tools
        .iter()
        .find(|tool| tool["name"] == "get_usenet_server_traffic")
        .expect("the Usenet traffic tool is found");
    assert_eq!(traffic["from_code"], true, "{traffic}");
    let declaration = traffic["declaration"].as_str().unwrap_or_default();
    assert!(
        declaration.contains("declare function get_usenet_server_traffic(args?: "),
        "{declaration}"
    );

    let named = ok(
        &router,
        &session,
        "describe_tools",
        json!({ "names": ["list_packages", "delete_packages"] }),
    )
    .await;
    let by_name: std::collections::BTreeMap<String, Value> = named["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| {
            (
                tool["name"].as_str().unwrap_or_default().to_owned(),
                tool.clone(),
            )
        })
        .collect();
    assert_eq!(by_name.len(), 2, "{named}");
    assert_eq!(by_name["list_packages"]["from_code"], true, "{named}");
    assert_eq!(by_name["delete_packages"]["from_code"], false, "{named}");
    let list_packages = by_name["list_packages"]["declaration"]
        .as_str()
        .unwrap_or_default();
    assert!(
        list_packages.contains("\n  limit?: number"),
        "{list_packages}"
    );
}
