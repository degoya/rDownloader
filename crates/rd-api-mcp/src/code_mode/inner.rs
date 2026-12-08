//! A program's inner calls, made the way a direct call is made (RD-1540-07), and the audit of
//! each run and each inner call.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rmcp::{
    RoleServer, ServerHandler,
    model::{CallToolRequestParams, CallToolResponse, ContentBlock},
    service::RequestContext,
};
use serde_json::Value;

use super::{
    CODE_MODE_ERROR, CODE_MODE_READ_ONLY,
    engine::{Dispatch, Failure, InnerAnswer, Outcome},
    reachable_from_code,
};
use crate::{AppState, RdMcpServer, audit};

/// The target kind the audit records of Code Mode name; the id is the tool.
const AUDIT_TARGET: &str = "mcp_tool";

/// How the engine's `rd.call` reaches the tools: through [`RdMcpServer`]'s own `call_tool`, with
/// the context of the request that started the run, so the token, the price of the arguments, the
/// mask and the untrusted notice are those of a direct call. `untrusted` is set once a tool that
/// quotes third parties answered.
pub(super) fn dispatch(
    server: RdMcpServer,
    context: RequestContext<RoleServer>,
    caller: audit::AuditContext,
    untrusted: Arc<AtomicBool>,
) -> Dispatch {
    Arc::new(move |tool, arguments| {
        let server = server.clone();
        let context = context.clone();
        let caller = caller.clone();
        let untrusted = Arc::clone(&untrusted);
        Box::pin(async move {
            let started = Instant::now();
            let answer = if reachable_from_code(&tool) {
                let request = CallToolRequestParams::new(tool.clone()).with_arguments(arguments);
                let answer = server.call_tool(request, context).await;
                if answer.is_ok() && crate::untrusted::carries_untrusted_text(&tool) {
                    untrusted.store(true, Ordering::SeqCst);
                }
                answer_of(answer)
            } else {
                Err(read_only(&tool))
            };
            record_call(&server.state, &caller, &tool, started.elapsed(), &answer).await;
            answer
        })
    })
}

/// The refusal of a tool a program may not call.
fn read_only(tool: &str) -> Failure {
    Failure {
        code: CODE_MODE_READ_ONLY.to_owned(),
        message: format!(
            "{tool} is not reachable from a program: only tools that read are (call it directly)"
        ),
        params: Some(serde_json::json!({ "tool": tool })),
    }
}

/// What the program receives from one answer: the JSON a direct caller would parse, or the
/// failure with the code a direct caller would read.
pub(super) fn answer_of(answer: Result<CallToolResponse, rmcp::ErrorData>) -> InnerAnswer {
    match answer {
        Ok(CallToolResponse::Complete(result)) => {
            let text = result.content.iter().find_map(|block| match block {
                ContentBlock::Text(content) => Some(content.text.as_str()),
                _ => None,
            });
            let parsed = text.map(|text| {
                serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::from(text))
            });
            if result.is_error == Some(true) {
                let body = parsed.unwrap_or(Value::Null);
                return Err(Failure {
                    code: body["code"].as_str().unwrap_or(CODE_MODE_ERROR).to_owned(),
                    message: body["error"]
                        .as_str()
                        .unwrap_or("the tool failed")
                        .to_owned(),
                    params: body.get("params").cloned(),
                });
            }
            Ok(result.structured_content.or(parsed).unwrap_or(Value::Null))
        }
        Ok(_) => Err(Failure {
            code: CODE_MODE_ERROR.to_owned(),
            message: "the tool asked for input a program cannot give".to_owned(),
            params: None,
        }),
        Err(error) => {
            let data = error.data.unwrap_or(Value::Null);
            let mut params = data.clone();
            if let Some(map) = params.as_object_mut() {
                map.remove("code");
                map.remove("tool");
            }
            Err(Failure {
                code: data["code"].as_str().unwrap_or(CODE_MODE_ERROR).to_owned(),
                message: error.message.into_owned(),
                params: params
                    .as_object()
                    .filter(|map| !map.is_empty())
                    .map(|_| params.clone()),
            })
        }
    }
}

/// The audit record of one inner call: the tool, how long it took and how it ended -- never
/// its arguments.
async fn record_call(
    state: &AppState,
    caller: &audit::AuditContext,
    tool: &str,
    took: Duration,
    answer: &InnerAnswer,
) {
    let event = match answer {
        Ok(_) => audit::AuditEvent::success(rd_core::AuditAction::McpCode),
        Err(failure) => {
            audit::AuditEvent::failure(rd_core::AuditAction::McpCode).detail("code", &failure.code)
        }
    };
    let event = event
        .by(caller)
        .target(AUDIT_TARGET, tool)
        .detail("step", "call")
        .detail("duration_ms", took.as_millis());
    audit::record(state, event).await;
}

/// The audit record of one run: how many inner calls it made, how long it took and how it ended.
pub(super) async fn record_run(
    state: &AppState,
    caller: &audit::AuditContext,
    outcome: &Outcome,
    calls: u32,
    took: Duration,
) {
    let event = match outcome {
        Outcome::Value(_) => audit::AuditEvent::success(rd_core::AuditAction::McpCode),
        Outcome::Limit(kind) => audit::AuditEvent::failure(rd_core::AuditAction::McpCode)
            .detail("code", super::CODE_MODE_LIMIT)
            .detail("limit", kind.as_str()),
        Outcome::Error { .. } => audit::AuditEvent::failure(rd_core::AuditAction::McpCode)
            .detail("code", CODE_MODE_ERROR),
    };
    let event = event
        .by(caller)
        .target(AUDIT_TARGET, "run_code")
        .detail("step", "run")
        .detail("calls", calls)
        .detail("duration_ms", took.as_millis());
    audit::record(state, event).await;
}
