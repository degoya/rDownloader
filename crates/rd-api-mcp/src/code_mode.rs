//! Code Mode (RD-1540-07): one program instead of many tool calls.
//!
//! A question that needs several tools cost the model one turn per call, and every intermediate
//! answer landed whole in its context. Here the model writes a short JavaScript program -- the
//! body of an `async` function -- that calls the tools with `await rd.call(name, args)`, filters
//! and joins their answers and returns only what was asked. `describe_tools` finds the tools by
//! keyword and gives their TypeScript signatures, so the whole list need not be loaded.
//!
//! **Read only.** `rd.call` reaches a tool only when every route it reaches is a `GET`
//! ([`reachable_from_code`]); every other tool, those that ask first and those that name a
//! script above all, answers `mcp.code_mode_read_only` inside the program. So Code Mode needs no
//! setting: it can do nothing the reading tools cannot do one by one.
//!
//! **The same rules as a direct call.** Each inner call goes through
//! [`RdMcpServer::call_tool`](rmcp::ServerHandler::call_tool) itself with the request's own
//! context: the token's scopes, the price of the arguments, the mask and the notice on third-party
//! text all apply exactly as they do to the call made directly. The answer of `run_code` ends with
//! the [untrusted content] notice as soon as one inner call was to a tool that quotes third parties.
//!
//! **Limits and audit.** The sandbox and its limits are [`engine`]'s; each run and each inner call
//! is an `mcp_code` audit record -- the tool, how long it took and how it ended, never its
//! arguments.

mod engine;
mod inner;
#[cfg(test)]
mod place_tests;
#[cfg(test)]
mod tests;
mod typescript;

use std::{
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::http::Method;
use rmcp::{
    RoleServer, handler::server::wrapper::Parameters, model::ContentBlock, schemars,
    service::RequestContext, tool, tool_router,
};
use serde::Deserialize;
use tokio::sync::Semaphore;

use super::{
    RdMcpServer, TOOL_ALSO_REACHES, TOOL_POLICY,
    error::{McpToolResult, api_error, json_result},
};
use crate::ApiError;
use engine::{LimitKind, Limits, Outcome};

/// A tool `rd.call` does not reach: it changes something, or is no tool.
pub(crate) const CODE_MODE_READ_ONLY: &str = "mcp.code_mode_read_only";
/// A run ended by one of its limits; `limit` names which.
pub(crate) const CODE_MODE_LIMIT: &str = "mcp.code_mode_limit";
/// The program failed: a syntax error or an exception it did not catch; `line` where known.
pub(crate) const CODE_MODE_ERROR: &str = "mcp.code_mode_error";
/// Every place was taken for [`PLACE_WAIT`]; the program did not run.
pub(crate) const CODE_MODE_BUSY: &str = "mcp.code_mode_busy";

/// The limits of every run (RD-1540-07).
pub(crate) const LIMITS: Limits = Limits {
    wall: Duration::from_secs(10),
    memory_bytes: 64 * 1024 * 1024,
    calls: 500,
    concurrent_calls: 8,
    result_bytes: 1024 * 1024,
};

/// Runs at once across the service; one more waits. Each holds a thread and up to the memory
/// limit, so a client firing programs in parallel cannot multiply that without bound. A place is
/// the run's until it has ended ([`engine::Place`]), its caller answered or not.
static RUNS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(MAX_RUNS)));
const MAX_RUNS: usize = 4;

/// How long a program waits for a place: longer than the runs before it take, so only one that
/// finds every place held past its limit is told to come back.
const PLACE_WAIT: Duration = Duration::from_secs(30);

/// Tools `describe_tools` answers at most in one call.
const MAX_DESCRIBED: usize = 25;

/// Never reached from a program, whatever their routes: the two Code Mode tools themselves (a
/// program starting programs), the tools that ask the person first (`confirm.rs`) and those that
/// may name a script (`script_gate.rs`). None of the latter two reaches only `GET` routes, so the
/// rule below already keeps them out; they are named so that no change of a route lets one in.
const NEVER_FROM_CODE: &[&str] = &[
    "clean_up_data_directory",
    "clear_audit_records",
    "clear_backup_history",
    "clear_content_index",
    "clear_download_history",
    "clear_log_records",
    "clear_notification_deliveries",
    "clear_remote_jobs",
    "clear_storage_operations",
    "clear_transfer_stats",
    "create_automation",
    "create_category",
    "delete_packages",
    "describe_tools",
    "discard_pending_notification_deliveries",
    "reset_automation_versions",
    "run_code",
    "update_automation",
    "update_category",
    "update_category_postprocess",
    "update_collector_package",
    "update_collector_packages",
    "update_package",
    "update_packages",
    "update_settings",
];

/// Whether a program may call `tool`: every route it reaches is a `GET`, and it is not named above.
pub(crate) fn reachable_from_code(tool: &str) -> bool {
    if NEVER_FROM_CODE.contains(&tool) {
        return false;
    }
    let mut routes = TOOL_POLICY
        .iter()
        .chain(TOOL_ALSO_REACHES)
        .filter(|entry| entry.tool == tool)
        .peekable();
    routes.peek().is_some() && routes.all(|entry| entry.method == Method::GET)
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct DescribeToolsParams {
    /// Words every tool found has in its name or description, e.g. `traffic` or `package speed`.
    #[serde(default)]
    pub query: Option<String>,
    /// Exact tool names to describe instead.
    #[serde(default)]
    pub names: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct RunCodeParams {
    /// The body of an async JavaScript function: `await rd.call(name, args)` calls a reading tool
    /// and answers its JSON; `return` gives the result. No `import`.
    pub code: String,
}

#[tool_router(router = code_mode_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Find tools by keyword (query: words in a tool's name or description, e.g. \"traffic\") or by exact names, and get their TypeScript signatures, written from their schemas: `declare function name(args: {...}): Promise<...>`. from_code says whether run_code may call the tool (only tools that read). At most 25 per answer; only tools this token may call."
    )]
    pub async fn describe_tools(
        &self,
        Parameters(params): Parameters<DescribeToolsParams>,
    ) -> McpToolResult {
        let offered = super::listing::offered(&self.tool_router, &super::granted_now());
        let words: Vec<String> = params
            .query
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let found: Vec<_> = offered
            .iter()
            .filter(|tool| match &params.names {
                Some(names) => names.iter().any(|name| *name == *tool.name),
                None => {
                    let text = format!(
                        "{} {}",
                        tool.name,
                        tool.description.as_deref().unwrap_or_default()
                    )
                    .to_lowercase();
                    words.iter().all(|word| text.contains(word.as_str()))
                }
            })
            .collect();
        let tools: Vec<serde_json::Value> = found
            .iter()
            .take(MAX_DESCRIBED)
            .map(|tool| {
                serde_json::json!({
                    "name": tool.name,
                    "from_code": reachable_from_code(&tool.name),
                    "declaration": typescript::declaration(tool),
                })
            })
            .collect();
        json_result(&serde_json::json!({
            "call": "inside run_code: const answer = await rd.call(\"name\", args)",
            "tools": tools,
            "total": found.len(),
            "truncated": found.len() > MAX_DESCRIBED,
        }))
    }

    #[tool(
        description = "Run a JavaScript program -- the body of an async function -- that calls reading tools with `await rd.call(name, args)` (the answer is the tool's JSON; a refusal throws an Error with code, tool and params), filters and joins their answers and returns only the result: one call instead of many, and the intermediate lists stay out of the conversation. describe_tools gives the signatures. Only tools that read are reachable; any other answers mcp.code_mode_read_only. The token's permissions apply to every inner call as to a direct one. No import, network, files, environment or timers. Limits per run: 10 s, 64 MiB, 500 calls (8 at once), 1 MiB result; beyond one the run ends with mcp.code_mode_limit naming it. A failure answers mcp.code_mode_error with the line; mcp.code_mode_busy means no program could start, try again later. Answers {result, calls}."
    )]
    pub async fn run_code(
        &self,
        Parameters(params): Parameters<RunCodeParams>,
        context: RequestContext<RoleServer>,
    ) -> McpToolResult {
        let Some(place) = place_in(&RUNS, PLACE_WAIT).await else {
            return Ok(api_error(ApiError::too_many_requests(
                CODE_MODE_BUSY,
                "Every place for a program is taken; try again later",
            )));
        };
        let audit = crate::audit::AuditContext::current();
        let untrusted = Arc::new(AtomicBool::new(false));
        let dispatch =
            inner::dispatch(self.clone(), context, audit.clone(), Arc::clone(&untrusted));
        let started = Instant::now();
        let (outcome, calls) = engine::run(params.code, LIMITS, dispatch, place).await;
        inner::record_run(&self.state, &audit, &outcome, calls, started.elapsed()).await;
        let mut answer = match outcome {
            Outcome::Value(result) => {
                json_result(&serde_json::json!({ "result": result, "calls": calls }))?
            }
            Outcome::Limit(kind) => api_error(limit_error(kind)),
            Outcome::Error { message, line } => {
                let mut error = ApiError::bad_request(CODE_MODE_ERROR, message);
                if let Some(line) = line {
                    error = error.with_param("line", line);
                }
                api_error(error)
            }
        };
        if untrusted.load(Ordering::SeqCst) {
            answer
                .content
                .push(ContentBlock::text(super::untrusted::NOTICE));
        }
        Ok(answer)
    }
}

/// A place among `runs`, or none when all stay taken for `wait`.
async fn place_in(runs: &Arc<Semaphore>, wait: Duration) -> Option<engine::Place> {
    tokio::time::timeout(wait, Arc::clone(runs).acquire_owned())
        .await
        .ok()?
        .ok()
        .map(Arc::new)
}

/// The refusal a reached limit answers with, naming the limit and its size.
fn limit_error(kind: LimitKind) -> ApiError {
    let max = match kind {
        LimitKind::Time => format!("{} s", LIMITS.wall.as_secs()),
        LimitKind::Memory => format!("{} MiB", LIMITS.memory_bytes / (1024 * 1024)),
        LimitKind::Calls => LIMITS.calls.to_string(),
        LimitKind::Result => format!("{} MiB", LIMITS.result_bytes / (1024 * 1024)),
    };
    ApiError::unprocessable(
        CODE_MODE_LIMIT,
        format!(
            "The program was stopped at its {} limit ({max})",
            kind.as_str()
        ),
    )
    .with_param("limit", kind.as_str())
    .with_param("max", max)
}
