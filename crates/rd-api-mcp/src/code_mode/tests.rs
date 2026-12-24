//! Code Mode without a service (RD-1540-07): the sandbox and its limits against a stand-in for
//! the tools, which tools a program reaches, how an answer reaches the program, and the
//! declarations against every tool's schema. The flows through `/mcp` are `rd-api`'s
//! `tests/mcp/mcp/everything_code_mode.rs`.

use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{
    CODE_MODE_ERROR, CODE_MODE_READ_ONLY, LIMITS, NEVER_FROM_CODE,
    engine::{self, Dispatch, Failure, LimitKind, Limits, Outcome, Place},
    inner::answer_of,
    reachable_from_code, typescript,
};
use crate::{RdMcpServer, TOOL_ALSO_REACHES, TOOL_POLICY};

/// Small limits, so a test of each ends quickly - all but the time: a program that is to end by
/// itself or at another limit has a minute, so a machine under load does not end it first
/// (RD-1620-02). The tests of the time limit take [`BRIEF`].
pub(super) const SMALL: Limits = Limits {
    wall: Duration::from_secs(60),
    memory_bytes: 16 * 1024 * 1024,
    calls: 5,
    concurrent_calls: 3,
    result_bytes: 1024,
};

/// [`SMALL`] with a second of time.
pub(super) const BRIEF: Limits = Limits {
    wall: Duration::from_secs(1),
    ..SMALL
};

/// A stand-in for the tools: `count` answers `{ "total": 3 }`, `refuse` fails with a code,
/// `slow` never answers, anything else answers its own arguments.
pub(super) fn tools() -> Dispatch {
    Arc::new(|name, arguments| {
        Box::pin(async move {
            match name.as_str() {
                "count" => Ok(json!({ "total": 3 })),
                "refuse" => Err(Failure {
                    code: "auth.scope_insufficient".to_owned(),
                    message: "refused".to_owned(),
                    params: Some(json!({ "scope": "api:admin" })),
                }),
                "slow" => std::future::pending().await,
                _ => Ok(Value::Object(arguments)),
            }
        })
    })
}

async fn run(source: &str, limits: Limits) -> (Outcome, u32) {
    engine::run(source.to_owned(), limits, tools(), a_place()).await
}

/// A place of its own, for a run whose place is not what is tested.
fn a_place() -> Place {
    let places = Arc::new(Semaphore::new(1));
    Arc::new(places.try_acquire_owned().expect("a free place"))
}

#[tokio::test]
async fn a_program_joins_two_answers_and_returns_only_the_sum() {
    let (outcome, calls) = run(
        "const a = await rd.call('count', {});\n\
         const b = await rd.call('echo', { total: 4 });\n\
         return a.total + b.total;",
        SMALL,
    )
    .await;
    assert_eq!(outcome, Outcome::Value(json!(7)));
    assert_eq!(calls, 2);
}

/// The one inner call before the loop tells who ended the run: the engine's own answer counts it,
/// the fallback for an engine that no longer answers knows of none. No upper bound on the clock
/// is needed for that, and a machine under load cannot break it.
#[tokio::test]
async fn an_endless_loop_ends_at_the_time_limit() {
    // Catching does not help either: the interrupt cannot be caught.
    for program in [
        "await rd.call('count', {}); while (true) {}",
        "await rd.call('count', {}); for (;;) { try { while (true) {} } catch (e) {} }",
    ] {
        // A busy machine can use the time up before the call is made: again, with twice of it.
        let mut limits = BRIEF;
        loop {
            let started = Instant::now();
            let (outcome, calls) = run(program, limits).await;
            assert_eq!(outcome, Outcome::Limit(LimitKind::Time));
            assert!(started.elapsed() >= limits.wall);
            if calls == 1 {
                break;
            }
            limits.wall *= 2;
            assert!(limits.wall <= SMALL.wall, "no run made its call: {program}");
        }
    }
}

#[tokio::test]
async fn waiting_on_a_slow_call_ends_at_the_time_limit() {
    // A busy machine can use the time up before the call is made: again, with twice of it.
    let mut limits = BRIEF;
    while limits.wall <= SMALL.wall {
        let (outcome, calls) = run("await rd.call('slow', {}); return 1;", limits).await;
        assert_eq!(outcome, Outcome::Limit(LimitKind::Time));
        if calls == 1 {
            return;
        }
        limits.wall *= 2;
    }
    panic!("no run made its call");
}

/// The time an engine needs to come up is not the program's (RD-1620-02). Here it takes longer
/// than the program's limit and the grace after it together. What is measured starts where the
/// engine is let go: a program that never ends by itself still has all of its time then, which a
/// machine under load can only lengthen (RD-1640-09).
#[tokio::test]
async fn an_engine_slow_to_start_takes_nothing_from_the_program_s_time() {
    const STARTS_AFTER: Duration = Duration::from_millis(3_200);
    let up = Arc::new(OnceLock::new());
    let set = Arc::clone(&up);
    let ((ended, ran), (outcome, calls)) = tokio::join!(
        async {
            let (outcome, _) = engine::run_after(
                move || {
                    std::thread::sleep(STARTS_AFTER);
                    let _ = set.set(Instant::now());
                },
                "while (true) {}".to_owned(),
                BRIEF,
                tools(),
                a_place(),
            )
            .await;
            (outcome, up.get().map(Instant::elapsed))
        },
        // One that ends by itself comes to its answer, with time enough on any machine.
        engine::run_after(
            || std::thread::sleep(STARTS_AFTER),
            "return (await rd.call('count', {})).total;".to_owned(),
            SMALL,
            tools(),
            a_place(),
        ),
    );
    assert_eq!(ended, Outcome::Limit(LimitKind::Time));
    let ran = ran.expect("the engine came up before the caller was answered");
    assert!(ran >= BRIEF.wall, "the program had only {ran:?}");
    assert_eq!((outcome, calls), (Outcome::Value(json!(3)), 1));
}

#[tokio::test]
async fn a_program_that_fills_its_memory_ends_at_the_memory_limit() {
    let (outcome, _) = run(
        "const kept = [];\nfor (;;) { kept.push(new Array(100000).fill(kept.length)); }",
        SMALL,
    )
    .await;
    assert_eq!(outcome, Outcome::Limit(LimitKind::Memory));
}

#[tokio::test]
async fn the_call_limit_ends_the_run_even_when_the_program_catches() {
    let (outcome, calls) = run(
        "for (let i = 0; i < 10; i++) { try { await rd.call('count', {}); } catch (e) {} }\n\
         return 'kept going';",
        SMALL,
    )
    .await;
    assert_eq!(outcome, Outcome::Limit(LimitKind::Calls));
    assert_eq!(calls, SMALL.calls);
}

#[tokio::test]
async fn no_more_calls_are_in_flight_than_the_limit_allows() {
    let busy = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let (now, peak) = (Arc::clone(&busy), Arc::clone(&most));
    let dispatch: Dispatch = Arc::new(move |_, _| {
        let (now, peak) = (Arc::clone(&now), Arc::clone(&peak));
        Box::pin(async move {
            let running = now.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(running, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(30)).await;
            now.fetch_sub(1, Ordering::SeqCst);
            Ok(json!(1))
        })
    });
    let limits = Limits { calls: 20, ..SMALL };
    let (outcome, calls) = engine::run(
        "const all = await Promise.all(Array.from({ length: 12 }, () => rd.call('n', {})));\n\
         return all.length;"
            .to_owned(),
        limits,
        dispatch,
        a_place(),
    )
    .await;
    assert_eq!(outcome, Outcome::Value(json!(12)));
    assert_eq!(calls, 12);
    assert!(most.load(Ordering::SeqCst) <= SMALL.concurrent_calls);
}

#[tokio::test]
async fn a_result_above_the_limit_is_not_answered() {
    let (outcome, _) = run("return 'x'.repeat(2000);", SMALL).await;
    assert_eq!(outcome, Outcome::Limit(LimitKind::Result));
    let (outcome, _) = run("return 'x'.repeat(100);", SMALL).await;
    assert_eq!(outcome, Outcome::Value(json!("x".repeat(100))));
}

#[tokio::test]
async fn the_program_finds_nothing_of_the_host() {
    let (outcome, _) = run(
        "return [typeof fetch, typeof require, typeof process, typeof std, typeof os,\n\
         typeof XMLHttpRequest, typeof setTimeout, typeof performance, typeof Deno];",
        SMALL,
    )
    .await;
    assert_eq!(
        outcome,
        Outcome::Value(Value::Array(vec![json!("undefined"); 9]))
    );
    let (outcome, _) = run(
        "try { await import('fs'); return 'loaded'; } catch (e) { return 'refused'; }",
        SMALL,
    )
    .await;
    assert_eq!(outcome, Outcome::Value(json!("refused")));
    let (outcome, _) = run("import fs from 'fs';\nreturn 1;", SMALL).await;
    assert!(
        matches!(outcome, Outcome::Error { .. }),
        "a static import is a syntax error: {outcome:?}"
    );
    // Date.now() is the one clock; it answers.
    let (outcome, _) = run("return typeof Date.now();", SMALL).await;
    assert_eq!(outcome, Outcome::Value(json!("number")));
}

#[tokio::test]
async fn an_uncaught_error_is_an_answer_with_its_line() {
    let (outcome, _) = run("const a = 1;\nthrow new Error('boom ' + a);", SMALL).await;
    let Outcome::Error { message, line } = outcome else {
        panic!("an error: {outcome:?}");
    };
    assert!(message.contains("boom 1"), "{message}");
    assert_eq!(line, Some(2));
    let (outcome, _) = run("return (;", SMALL).await;
    assert!(matches!(outcome, Outcome::Error { .. }), "{outcome:?}");
}

#[tokio::test]
async fn a_refused_inner_call_throws_its_code_into_the_program() {
    let (outcome, _) = run(
        "try { await rd.call('refuse', {}); return 'reached'; }\n\
         catch (e) { return [e.code, e.tool, e.params.scope]; }",
        SMALL,
    )
    .await;
    assert_eq!(
        outcome,
        Outcome::Value(json!(["auth.scope_insufficient", "refuse", "api:admin"]))
    );
    let (outcome, _) = run(
        "try { await rd.call('echo', 'no object'); } catch (e) { return e.name; }",
        SMALL,
    )
    .await;
    assert_eq!(outcome, Outcome::Value(json!("TypeError")));
}

#[test]
fn a_line_is_counted_from_the_program_s_first_line() {
    assert_eq!(
        engine::line_of("Error: x\n    at <anonymous> (eval_script:3:9)\n"),
        Some(2)
    );
    assert_eq!(engine::line_of("    at eval_script:1:1"), Some(1));
    assert_eq!(engine::line_of("no position"), None);
}

/// The job's numbers, held so a change of one is a decision.
#[test]
fn the_limits_are_the_job_s() {
    assert_eq!(LIMITS.wall, Duration::from_secs(10));
    assert_eq!(LIMITS.memory_bytes, 64 * 1024 * 1024);
    assert_eq!(LIMITS.calls, 500);
    assert_eq!(LIMITS.concurrent_calls, 8);
    assert_eq!(LIMITS.result_bytes, 1024 * 1024);
}

#[test]
fn only_tools_that_read_are_reached_from_code() {
    for entry in TOOL_POLICY {
        if reachable_from_code(entry.tool) {
            assert!(
                TOOL_POLICY
                    .iter()
                    .chain(TOOL_ALSO_REACHES)
                    .filter(|route| route.tool == entry.tool)
                    .all(|route| route.method == axum::http::Method::GET),
                "{} reaches more than GET routes",
                entry.tool
            );
        }
    }
    for tool in ["list_packages", "list_downloads", "get_status_summary"] {
        assert!(reachable_from_code(tool), "{tool}");
    }
    for tool in [
        "delete_packages",
        "update_settings",
        "add_downloads",
        "run_code",
        "describe_tools",
        "no_such_tool",
    ] {
        assert!(!reachable_from_code(tool), "{tool}");
    }
    let router = RdMcpServer::router();
    for tool in NEVER_FROM_CODE {
        assert!(router.get(tool).is_some(), "{tool} is not a tool");
    }
    let mut sorted = NEVER_FROM_CODE.to_vec();
    sorted.sort_unstable();
    assert_eq!(sorted, NEVER_FROM_CODE);
}

#[test]
fn an_answer_reaches_the_program_as_a_direct_caller_reads_it() {
    let data = CallToolResult::success(vec![ContentBlock::text(r#"{"total":2}"#)]);
    assert_eq!(answer_of(Ok(data.into())), Ok(json!({ "total": 2 })));

    let failed = CallToolResult::error(vec![ContentBlock::text(
        r#"{"error":"not found","code":"queue.package_not_found","params":{"id":"x"}}"#,
    )]);
    let Err(failure) = answer_of(Ok(failed.into())) else {
        panic!("a failure");
    };
    assert_eq!(failure.code, "queue.package_not_found");
    assert_eq!(failure.params, Some(json!({ "id": "x" })));

    let refused = rmcp::ErrorData::invalid_request(
        "no permission",
        Some(json!({ "code": "auth.scope_insufficient", "scope": "api:admin", "tool": "t" })),
    );
    let Err(failure) = answer_of(Err(refused)) else {
        panic!("a refusal");
    };
    assert_eq!(failure.code, "auth.scope_insufficient");
    assert_eq!(failure.params, Some(json!({ "scope": "api:admin" })));

    let bare = rmcp::ErrorData::internal_error("broke", None);
    let Err(failure) = answer_of(Err(bare)) else {
        panic!("a failure");
    };
    assert_eq!(failure.code, CODE_MODE_ERROR);
    assert_ne!(failure.code, CODE_MODE_READ_ONLY);
}

/// Every tool's declaration names each of its parameters, optional exactly where the schema does
/// not require it, and is well formed: the brackets balance and it declares the tool's name.
#[test]
fn every_declaration_matches_its_schema() {
    for tool in RdMcpServer::router().list_all() {
        let declaration = typescript::declaration(&tool);
        assert!(
            declaration.contains(&format!("declare function {}(args", tool.name)),
            "{declaration}"
        );
        assert!(declaration.ends_with(';'), "{declaration}");
        let code = without_strings(
            &declaration
                .lines()
                .filter(|line| {
                    !line.trim_start().starts_with('*') && !line.trim_start().starts_with("/**")
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        for (open, close) in [('{', '}'), ('(', ')'), ('<', '>'), ('[', ']')] {
            assert_eq!(
                code.matches(open).count(),
                code.matches(close).count(),
                "{} has unbalanced {open}{close}: {declaration}",
                tool.name
            );
        }
        let schema = &tool.input_schema;
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let properties = schema.get("properties").and_then(Value::as_object);
        for name in properties.into_iter().flat_map(|map| map.keys()) {
            let mark = if required.contains(&name.as_str()) {
                ""
            } else {
                "?"
            };
            let line = format!("\n  {}{mark}: ", typescript::key(name));
            assert!(
                declaration.contains(&line),
                "{}: {name} is missing or wrongly optional in\n{declaration}",
                tool.name
            );
        }
        if required.is_empty() {
            assert!(declaration.contains("(args?: "), "{declaration}");
        }
    }
}

/// `code` without its string literals, whose brackets are text.
fn without_strings(code: &str) -> String {
    let mut kept = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for character in code.chars() {
        if quoted {
            match character {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
        } else if character == '"' {
            quoted = true;
        } else {
            kept.push(character);
        }
    }
    kept
}

#[test]
fn a_declaration_writes_the_shapes_schemars_produces() {
    let tool = rmcp::model::Tool::new(
        "sample",
        "A sample. */ cannot close the comment",
        Arc::new(
            json!({
                "type": "object",
                "required": ["kind"],
                "properties": {
                    "kind": { "$ref": "#/$defs/Kind" },
                    "limit": { "type": ["integer", "null"], "description": "At most this many." },
                    "ids": { "type": "array", "items": { "type": "string" } },
                    "body": { "type": "object", "additionalProperties": true },
                    "odd-name": { "anyOf": [{ "type": "boolean" }, { "type": "null" }] }
                },
                "$defs": { "Kind": { "type": "string", "enum": ["a", "b"] } }
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        ),
    );
    let declaration = typescript::declaration(&tool);
    assert!(
        declaration.contains("  kind: \"a\" | \"b\";"),
        "{declaration}"
    );
    assert!(
        declaration.contains("  limit?: number | null;"),
        "{declaration}"
    );
    assert!(
        declaration.contains("  ids?: Array<string>;"),
        "{declaration}"
    );
    assert!(
        declaration.contains("  body?: { [key: string]: unknown };"),
        "{declaration}"
    );
    assert!(
        declaration.contains("  \"odd-name\"?: boolean | null;"),
        "{declaration}"
    );
    assert!(declaration.contains("*\\/ cannot close"), "{declaration}");
    assert!(
        declaration.contains("): Promise<unknown>;"),
        "{declaration}"
    );
}
