//! The sandbox a Code Mode program runs in (RD-1540-07): QuickJS-NG through `rquickjs`.
//!
//! **Why QuickJS in the process.** The job asked for an engine whose time limit ends
//! `while (true) {}` for certain, with a memory limit beside it. QuickJS polls an interrupt
//! handler on every backward jump, every call and inside the regular expression engine; once the
//! handler says stop, it throws an exception the program cannot catch. `JS_SetMemoryLimit` caps
//! the runtime's own allocator, and an allocation above it is an exception rather than an abort.
//! The decision and the alternatives are recorded in the job file.
//!
//! **What the program sees.** A context with the language itself and nothing of the host: base
//! objects, `Date`, `RegExp`, `JSON`, `Map`/`Set`, typed arrays, promises and `eval` -- no
//! `performance` (no clock beside `Date.now()`), no module loader (so `import` fails), no
//! `quickjs-libc` (no `std`, `os`, files, sockets, timers or environment), no `fetch`, no
//! `require`, no `process`. One global is added: `rd`, whose only member `rd.call(name, args)`
//! hands a call to the [`Dispatch`] the caller provides and answers its JSON.
//!
//! **Where it runs.** On a thread of its own with a current-thread Tokio runtime, so a busy
//! program never holds a worker of the service's runtime; the inner calls are spawned onto the
//! service's runtime and awaited from here. The thread and each inner call hold the run's
//! [`Place`], so it is free again once the run has really ended, not when its caller was
//! answered (RD-1620-14).
//!
//! **What the time limit reaches.** QuickJS ends a program where it asks the interrupt handler,
//! and a built-in function may run to its end before the next question. The caller is answered
//! [`GRACE`] after the limit all the same; the thread ends at the next question, and the run
//! keeps its place until then (`docs/security/mcp.md`, M-CODE-DOS).
//!
//! Every way out of the thread is an [`Outcome`]: a
//! failure inside it -- a panic included -- is an answer, never a panic of the service.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Coerced, Ctx, Exception, FromJs,
    Function, Object, Promise, Value,
    context::intrinsic,
    function::{Async, Opt},
};
use serde_json::{Map, Value as Json};
use tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, Semaphore, oneshot},
};

/// The file name QuickJS gives an evaluated script, which its error positions name.
const FILE: &str = "eval_script";

/// The stack of the engine's thread, and the part of it QuickJS may use for the program's own
/// recursion: deep recursion ends in a `RangeError` long before the thread's stack does.
const THREAD_STACK: usize = 8 * 1024 * 1024;
const SCRIPT_STACK: usize = 1024 * 1024;

/// How long past its wall-clock limit a run is waited for before it is answered as timed out
/// without the engine's word. The interrupt handler ends a busy program well inside it; this
/// covers a native operation that runs long between two polls.
const GRACE: Duration = Duration::from_secs(2);

/// How long the engine may take to come up before the program's first statement. Its own limit
/// and not part of the program's: on a machine that is short of memory or processor time the
/// first run waited seconds for the engine's code, and the program was answered as timed out
/// before it had begun (RD-1620-02).
const STARTUP: Duration = Duration::from_secs(30);

/// What one run may use.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Wall-clock time from the first statement, inner calls included.
    pub(crate) wall: Duration,
    /// Bytes the engine's heap may hold.
    pub(crate) memory_bytes: usize,
    /// Inner calls in all.
    pub(crate) calls: u32,
    /// Inner calls in flight at once; one more waits for a free place.
    pub(crate) concurrent_calls: usize,
    /// Bytes of the result as JSON.
    pub(crate) result_bytes: usize,
}

/// Which limit ended a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LimitKind {
    Time,
    Memory,
    Calls,
    Result,
}

impl LimitKind {
    /// The word the `limit` parameter of `mcp.code_mode_limit` carries.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Memory => "memory",
            Self::Calls => "calls",
            Self::Result => "result",
        }
    }
}

/// How a run ended.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    /// The program's return value, as JSON (`undefined` is `null`).
    Value(Json),
    /// A limit ended it; whatever it would have returned is discarded.
    Limit(LimitKind),
    /// The program failed: a syntax error, an uncaught exception, an inner call it did not catch.
    /// The line counts from the program's first line.
    Error { message: String, line: Option<u32> },
}

impl Outcome {
    fn internal(message: impl std::fmt::Display) -> Self {
        Self::Error {
            message: format!("the program could not be run: {message}"),
            line: None,
        }
    }
}

/// A refused or failed inner call, as the program sees it: an `Error` whose `code`, `tool` and
/// `params` carry what a direct call would have answered.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Failure {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) params: Option<Json>,
}

/// The answer of one inner call.
pub(crate) type InnerAnswer = Result<Json, Failure>;

/// How an inner call is made: a tool name and its arguments in, its JSON or its failure out.
/// Called on the engine's thread; the future it returns runs on the service's runtime.
pub(crate) type Dispatch = Arc<
    dyn Fn(String, Map<String, Json>) -> Pin<Box<dyn Future<Output = InnerAnswer> + Send>>
        + Send
        + Sync,
>;

/// A run's place among those that may run at once: held by the engine's thread and by every
/// inner call under way, given back with the last of them.
pub(crate) type Place = Arc<OwnedSemaphorePermit>;

/// What `rd.call` shares with the run: the limits it counts against and the way out.
struct Bridge {
    limits: Limits,
    calls: AtomicU32,
    concurrent: Arc<Semaphore>,
    /// Set once, by the first limit reached; the interrupt handler ends the program from then on.
    stopped: Arc<OnceLock<LimitKind>>,
    dispatch: Dispatch,
    handle: Handle,
    place: Place,
}

/// Runs `source` -- the body of an `async` function -- under `limits`, its inner calls through
/// `dispatch`, and answers how it ended along with the number of inner calls it made. `place` is
/// given back when the run has ended, which may be after the answer.
pub(crate) async fn run(
    source: String,
    limits: Limits,
    dispatch: Dispatch,
    place: Place,
) -> (Outcome, u32) {
    run_after(|| {}, source, limits, dispatch, place).await
}

/// [`run`], with `before` called on the engine's thread ahead of everything else: how a test
/// makes the engine slow to come up.
pub(super) async fn run_after(
    before: impl FnOnce() + Send + 'static,
    source: String,
    limits: Limits,
    dispatch: Dispatch,
    place: Place,
) -> (Outcome, u32) {
    let handle = Handle::current();
    let (sender, receiver) = oneshot::channel();
    let (begin, begun) = oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("rd-code-mode".to_owned())
        .stack_size(THREAD_STACK)
        .spawn(move || {
            before();
            let answer = match tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                Ok(local) => {
                    let place = Arc::clone(&place);
                    local.block_on(execute(source, limits, dispatch, handle, place, begin))
                }
                Err(error) => (Outcome::internal(error), 0),
            };
            // The engine is gone, so whoever waits for the place may have it.
            drop(place);
            // The receiver is gone only when the caller stopped waiting; nobody is left to tell.
            let _ = sender.send(answer);
        });
    if let Err(error) = spawned {
        return (Outcome::internal(error), 0);
    }
    // An error is the thread's end before the program began; its answer below says why.
    if tokio::time::timeout(STARTUP, begun).await.is_err() {
        return (Outcome::internal("the engine did not start in time"), 0);
    }
    match tokio::time::timeout(limits.wall + GRACE, receiver).await {
        Ok(Ok(answer)) => answer,
        // The thread ended without an answer: it panicked.
        Ok(Err(_)) => (Outcome::internal("the engine stopped unexpectedly"), 0),
        Err(_) => (Outcome::Limit(LimitKind::Time), 0),
    }
}

/// The run itself, on the engine's thread. `begin` is told when the engine is up and the
/// program's time starts.
async fn execute(
    source: String,
    limits: Limits,
    dispatch: Dispatch,
    handle: Handle,
    place: Place,
    begin: oneshot::Sender<()>,
) -> (Outcome, u32) {
    let runtime = match AsyncRuntime::new() {
        Ok(runtime) => runtime,
        Err(error) => return (Outcome::internal(error), 0),
    };
    runtime.set_memory_limit(limits.memory_bytes).await;
    runtime.set_max_stack_size(SCRIPT_STACK).await;
    let stopped: Arc<OnceLock<LimitKind>> = Arc::new(OnceLock::new());
    // Everything of the language, nothing of the host: no `Performance` (a second clock) and
    // no `Proxy`, which a read-only program does not need.
    type Language = (
        intrinsic::Date,
        intrinsic::Eval,
        intrinsic::RegExpCompiler,
        intrinsic::RegExp,
        intrinsic::Json,
        intrinsic::MapSet,
        intrinsic::TypedArrays,
        intrinsic::Promise,
    );
    let context = match AsyncContext::custom::<Language>(&runtime).await {
        Ok(context) => context,
        Err(error) => return (Outcome::internal(error), 0),
    };
    let bridge = Arc::new(Bridge {
        limits,
        calls: AtomicU32::new(0),
        concurrent: Arc::new(Semaphore::new(limits.concurrent_calls)),
        stopped: Arc::clone(&stopped),
        dispatch,
        handle,
        place,
    });
    // The program's time starts here, with the engine up, not with the thread.
    // A caller that stopped waiting for the engine has its answer; nothing runs after it.
    let deadline = Instant::now() + limits.wall;
    if begin.send(()).is_err() {
        return (Outcome::internal("the caller stopped waiting"), 0);
    }
    let watched = Arc::clone(&stopped);
    runtime
        .set_interrupt_handler(Some(Box::new(move || {
            if Instant::now() >= deadline {
                let _ = watched.set(LimitKind::Time);
            }
            watched.get().is_some()
        })))
        .await;
    let shared = Arc::clone(&bridge);
    let evaluated = tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        context.async_with(async move |ctx| evaluate(ctx, &source, shared).await),
    )
    .await;
    let calls = bridge.calls.load(Ordering::SeqCst).min(bridge.limits.calls);
    let outcome = match evaluated {
        // Waiting on inner calls polls no interrupt handler; the deadline ends that wait.
        Err(_) => Outcome::Limit(LimitKind::Time),
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => Outcome::Error {
            message: error.to_string(),
            line: None,
        },
    };
    // A limit decides, whatever the program made of the exception it caused.
    match stopped.get() {
        Some(kind) => (Outcome::Limit(*kind), calls),
        None => (outcome, calls),
    }
}

/// Installs `rd`, evaluates the program and turns its result into JSON.
async fn evaluate<'js>(ctx: Ctx<'js>, source: &str, bridge: Arc<Bridge>) -> Outcome {
    let limits = bridge.limits;
    if let Err(error) = install(&ctx, bridge).catch(&ctx) {
        return failed(error);
    }
    // The body is wrapped on lines of its own, so its first line is the script's second.
    let wrapped = format!("(async () => {{\n{source}\n}})()");
    let promise = match ctx.eval::<Promise, _>(wrapped).catch(&ctx) {
        Ok(promise) => promise,
        Err(error) => return failed(error),
    };
    let value = match promise.into_future::<Value>().await.catch(&ctx) {
        Ok(value) => value,
        Err(error) => return failed(error),
    };
    let text = match ctx.json_stringify(value).catch(&ctx) {
        Ok(Some(text)) => match text.to_string() {
            Ok(text) => text,
            Err(error) => return Outcome::internal(error),
        },
        // `undefined`, a function or a symbol has no JSON.
        Ok(None) => "null".to_owned(),
        Err(error) => return failed(error),
    };
    if text.len() > limits.result_bytes {
        return Outcome::Limit(LimitKind::Result);
    }
    match serde_json::from_str(&text) {
        Ok(json) => Outcome::Value(json),
        Err(error) => Outcome::internal(error),
    }
}

/// Puts `rd.call` into the global scope.
fn install<'js>(ctx: &Ctx<'js>, bridge: Arc<Bridge>) -> rquickjs::Result<()> {
    let call = Function::new(
        ctx.clone(),
        Async(move |ctx: Ctx<'js>, name: String, args: Opt<Value<'js>>| {
            let bridge = Arc::clone(&bridge);
            async move { bridge.call(ctx, name, args.0).await }
        }),
    )?
    .with_name("call")?;
    let rd = Object::new(ctx.clone())?;
    rd.set("call", call)?;
    ctx.globals().set("rd", rd)
}

impl Bridge {
    /// One `rd.call`: counted, limited, handed to the service, answered as JSON or thrown.
    async fn call<'js>(
        &self,
        ctx: Ctx<'js>,
        name: String,
        args: Option<Value<'js>>,
    ) -> rquickjs::Result<Value<'js>> {
        let made = self.calls.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        if made > self.limits.calls {
            let _ = self.stopped.set(LimitKind::Calls);
            return Err(throw(&ctx, &limit_failure(LimitKind::Calls), &name));
        }
        let arguments = match args {
            Some(value) if !value.is_undefined() && !value.is_null() => {
                match arguments_of(&ctx, value)? {
                    Some(arguments) => arguments,
                    None => {
                        return Err(Exception::throw_type(
                            &ctx,
                            "rd.call takes the tool's arguments as an object",
                        ));
                    }
                }
            }
            _ => Map::new(),
        };
        let Ok(place) = Arc::clone(&self.concurrent).acquire_owned().await else {
            return Err(Exception::throw_internal(&ctx, "the run is ending"));
        };
        let made = (self.dispatch)(name.clone(), arguments);
        let run = Arc::clone(&self.place);
        let answer = self
            .handle
            .spawn(async move {
                let answer = made.await;
                drop(run);
                answer
            })
            .await;
        drop(place);
        match answer {
            Ok(Ok(json)) => match serde_json::to_string(&json) {
                Ok(text) => ctx.json_parse(text),
                Err(error) => Err(Exception::throw_internal(&ctx, &error.to_string())),
            },
            Ok(Err(failure)) => Err(throw(&ctx, &failure, &name)),
            Err(error) => Err(Exception::throw_internal(&ctx, &error.to_string())),
        }
    }
}

/// The arguments as a JSON object, or `None` when they are not one.
fn arguments_of<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> rquickjs::Result<Option<Map<String, Json>>> {
    let Some(text) = ctx.json_stringify(value)? else {
        return Ok(None);
    };
    match serde_json::from_str(&text.to_string()?) {
        Ok(Json::Object(map)) => Ok(Some(map)),
        _ => Ok(None),
    }
}

/// The failure a limit reached inside `rd.call` throws, before the run ends.
fn limit_failure(kind: LimitKind) -> Failure {
    Failure {
        code: super::CODE_MODE_LIMIT.to_owned(),
        message: format!("this run reached its {} limit", kind.as_str()),
        params: Some(serde_json::json!({ "limit": kind.as_str() })),
    }
}

/// Throws `failure` as an `Error` carrying `code`, `tool` and `params`.
fn throw<'js>(ctx: &Ctx<'js>, failure: &Failure, tool: &str) -> rquickjs::Error {
    match error_object(ctx, failure, tool) {
        Ok(error) => ctx.throw(error.into_value()),
        Err(error) => error,
    }
}

/// The `Error` [`throw`] throws.
fn error_object<'js>(
    ctx: &Ctx<'js>,
    failure: &Failure,
    tool: &str,
) -> rquickjs::Result<Object<'js>> {
    let error = Exception::from_message(ctx.clone(), &failure.message)?.into_object();
    error.set("code", failure.code.as_str())?;
    error.set("tool", tool)?;
    if let Some(params) = &failure.params
        && let Ok(text) = serde_json::to_string(params)
    {
        error.set("params", ctx.json_parse(text)?)?;
    }
    Ok(error)
}

/// How an exception that left the program ends the run.
fn failed(error: CaughtError<'_>) -> Outcome {
    match error {
        CaughtError::Error(rquickjs::Error::Allocation) => Outcome::Limit(LimitKind::Memory),
        CaughtError::Error(error) => Outcome::internal(error),
        CaughtError::Exception(exception) => {
            let message = exception.message().unwrap_or_default();
            if message == "out of memory" {
                return Outcome::Limit(LimitKind::Memory);
            }
            let code = exception.get::<_, Option<String>>("code").ok().flatten();
            let line = exception.stack().as_deref().and_then(line_of);
            Outcome::Error {
                message: match code {
                    Some(code) => format!("{message} ({code})"),
                    None => message,
                },
                line,
            }
        }
        CaughtError::Value(value) => {
            let ctx = value.ctx().clone();
            let shown = Coerced::<String>::from_js(&ctx, value)
                .map(|coerced| coerced.0)
                .unwrap_or_default();
            Outcome::Error {
                message: format!("uncaught {shown}"),
                line: None,
            }
        }
    }
}

/// The line of the program a stack names first, counted from the program's own first line.
pub(crate) fn line_of(stack: &str) -> Option<u32> {
    let at = stack.find(&format!("{FILE}:"))? + FILE.len() + 1;
    let digits: String = stack[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let line: u32 = digits.parse().ok()?;
    // Line 1 is the wrapper's; the program starts on line 2.
    Some(line.saturating_sub(1).max(1))
}
