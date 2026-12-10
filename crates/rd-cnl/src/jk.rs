//! The Click'n'Load key: read straight out of the `jk` field, or evaluated from its script in
//! a bounded sandbox. The agent and the service run it; the browser extension never does
//! (RD-1260-10).
//!
//! **The sandbox** is QuickJS-NG through `rquickjs`, the engine MCP Code Mode runs in as well
//! (RD-1560-38; `rd-api-mcp`'s `code_mode::engine`). It replaced Boa, which had no interrupt
//! hook. The limits Boa held are kept, each in the form QuickJS offers:
//!
//! - Boa's instruction budget (100 000) and loop budget (10 000 iterations) are a work budget
//!   ([`MAX_JS_TICKS`]): QuickJS counts a tick for every backward jump and every call and asks
//!   the interrupt handler every [`TICKS_PER_POLL`] ticks; the handler refuses once the budget is
//!   spent, and the exception it causes cannot be caught by the script.
//! - The same handler refuses once [`JK_BUDGET`] has passed, so a script also ends on time when
//!   its time goes into native work between two ticks.
//! - Boa's recursion and stack limits are the engine's stack limit ([`MAX_JS_STACK`]): deep
//!   recursion is a `RangeError`, never an overflow of the thread's stack.
//! - New beside them: a heap limit ([`MAX_JS_HEAP`]), above which an allocation is an exception.
//!
//! The language is the same as Boa's: the standard built-ins, no host. No `console`, no timers,
//! no `performance`, no module loader, no `quickjs-libc`; `Atomics.wait` refuses to block, as
//! QuickJS's runtime does unless it is told otherwise (Boa's `can_block(false)`).

use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use regex::Regex;
use rquickjs::{
    CatchResultExt, Coerced, Context as JsContext, FromJs, Runtime, Value, context::intrinsic,
};
use tokio::sync::Semaphore;

const MAX_JK_BYTES: usize = 32 * 1024;

/// The work a `jk` script may do, in QuickJS's ticks: one per backward jump -- every loop
/// iteration -- and one per call. Boa allowed 10 000 iterations of a loop within 100 000
/// instructions; twice the loop budget is the same order, and a real `jk` needs a few dozen.
pub(crate) const MAX_JS_TICKS: u32 = 20_000;

/// How many ticks QuickJS counts between two questions to the interrupt handler
/// (`JS_INTERRUPT_COUNTER_INIT` in `quickjs.c`); its regular expression engine asks on its own
/// count, which then spends the budget as well.
const TICKS_PER_POLL: u32 = 10_000;

/// Bytes the engine's heap may hold. A `jk` script is at most 32 KiB and answers 128 bytes; the
/// runtime and the built-ins take a few hundred KiB of this.
const MAX_JS_HEAP: usize = 8 * 1024 * 1024;

/// The part of the sandbox thread's stack QuickJS may use for the script's own recursion and
/// for parsing it, and the thread's stack beside it.
const MAX_JS_STACK: usize = 256 * 1024;
const SANDBOX_THREAD_STACK: usize = 1024 * 1024;

/// How long the caller waits for a `jk` script to produce a key, and how long the script may
/// run: the interrupt handler ends it at the same moment.
const JK_BUDGET: Duration = Duration::from_millis(250);

/// What one evaluation may spend: ticks and time, whichever runs out first.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budget {
    pub(crate) ticks: u32,
    pub(crate) deadline: Instant,
}

impl Budget {
    /// The production budget: [`MAX_JS_TICKS`], and `time` from now.
    pub(crate) fn within(time: Duration) -> Self {
        Self {
            ticks: MAX_JS_TICKS,
            deadline: Instant::now() + time,
        }
    }
}

/// How many `jk` scripts may be evaluated at the same time.
///
/// Two, because a person answering a Click'n'Load button does it once; anything beyond that is
/// either a retry or a page trying to keep the agent, or the service, busy. See [`JK_SLOTS`] for
/// why the number has to exist at all.
pub(crate) const MAX_CONCURRENT_JK: usize = 2;

/// The slots a `jk` evaluation runs in.
///
/// The engine ends a script itself: the interrupt handler stops it when its work budget or its
/// time ([`JK_BUDGET`]) is spent, so a slot is free again about when the caller stops waiting.
/// Under Boa, which had no interrupt hook, `tokio::time::timeout` only ever ended the *waiting*,
/// and each call used to hold a thread of tokio's blocking pool -- the pool `arboard` reads the
/// clipboard on and `notify_rust` raises notifications on -- until the instruction budget ran
/// out.
///
/// The evaluation still runs on a thread of its own rather than on the blocking pool or on the
/// caller's worker, so even its quarter of a second of work never delays the clipboard, the
/// notifications or the next request; and this semaphore caps how many such threads can exist,
/// so a page cannot open one per request. A caller that finds no free slot is refused at once
/// instead of queuing.
pub(crate) static JK_SLOTS: Semaphore = Semaphore::const_new(MAX_CONCURRENT_JK);

/// A quoted 32-character hexadecimal literal: the static Click'n'Load key as a script writes it.
///
/// Anchored on the quotes on purpose. The pattern used to be a bare `([0-9a-f]{32})`, which
/// matches *anywhere*: an unrelated 32-digit identifier in the script, or the first half of a
/// 64-digit literal, silently became the key. Decryption then failed with "invalid CNL padding"
/// and nothing said the key had come from the wrong place. With the quotes required, a 64-digit
/// literal no longer matches at all, and more than one match is reported as ambiguous rather
/// than resolved by taking the first.
static QUOTED_STATIC_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"['"]([0-9a-fA-F]{32})['"]"#).expect("static CNL key regex"));

/// The first function declaration in a `jk` script, which is the one that is called.
///
/// `LazyLock` for the same reason as [`QUOTED_STATIC_KEY`] and as
/// `rd_collector::links::URL_PATTERN`: this sits in the request path, and recompiling a regex
/// per request is work a caller gets to ask for for free.
static JK_FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)function\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\(").expect("static CNL jk regex")
});

/// Reads the key straight out of the `jk` field, when it is unambiguously there.
///
/// Three outcomes, and the middle one is the point of this function (RD-109-02):
///
/// - `Ok(Some(key))` — the field is the key itself, or the script contains exactly one quoted
///   32-digit hexadecimal literal.
/// - `Ok(None)` — there is no literal key; the script has to be evaluated.
/// - `Err(..)` — the script contains more than one candidate. That is refused rather than
///   resolved by taking the first, which is what the old unanchored pattern did.
pub(crate) fn extract_static_key(source: &str) -> Result<Option<[u8; 16]>> {
    let trimmed = source.trim();
    // The `key` form: the field is the key, nothing else.
    if trimmed.len() == 32 && trimmed.chars().all(|value| value.is_ascii_hexdigit()) {
        return decode_key(trimmed).map(Some);
    }
    let mut candidates: Vec<String> = QUOTED_STATIC_KEY
        .captures_iter(trimmed)
        .filter_map(|capture| capture.get(1))
        .map(|value| value.as_str().to_ascii_lowercase())
        .collect();
    candidates.dedup();
    candidates.sort_unstable();
    candidates.dedup();
    match candidates.len() {
        0 => Ok(None),
        1 => decode_key(&candidates[0]).map(Some),
        count => bail!(
            "CNL jk contains {count} different 128-bit hexadecimal literals; which one is the \
             key cannot be guessed"
        ),
    }
}

pub(crate) async fn resolve_key(source: &str) -> Result<[u8; 16]> {
    resolve_key_within(source, JK_BUDGET).await
}

/// The body of [`resolve_key`], with the budget passed in so a test can drive the expiry.
pub(crate) async fn resolve_key_within(source: &str, budget: Duration) -> Result<[u8; 16]> {
    if let Some(key) = extract_static_key(source)? {
        return Ok(key);
    }
    if source.len() > MAX_JK_BYTES {
        bail!("CNL jk script exceeds its size limit");
    }
    // `try_acquire`, not `acquire`: a caller that finds every slot taken is told so now rather
    // than joining a queue that a page could make arbitrarily long.
    let permit = JK_SLOTS
        .try_acquire()
        .map_err(|_| anyhow::anyhow!("CNL jk evaluation slots are all busy"))?;
    let source = source.to_owned();
    let limits = Budget::within(budget);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    // A thread of this crate's own, never tokio's blocking pool: the evaluation's work then
    // costs a thread that nothing else wanted, instead of one the clipboard and the desktop
    // notifications were going to need.
    std::thread::Builder::new()
        .name("cnl-jk".to_owned())
        .stack_size(SANDBOX_THREAD_STACK)
        .spawn(move || {
            // Released when the thread really ends, not when the caller stops waiting — so the
            // cap counts scripts that are still running, which is the thing worth capping.
            let _permit = permit;
            let _ = sender.send(evaluate_jk(&source, limits));
        })
        .context("start the CNL jk sandbox thread")?;
    let result = tokio::time::timeout(budget, receiver)
        .await
        .context("CNL jk execution timed out")?
        .context("CNL jk sandbox ended without a result")??;
    decode_key(&result)
}

/// Evaluates a `jk` script under `budget` on the calling thread and answers what its function
/// returned, as a string. Nothing here depends on the thread [`resolve_key_within`] starts: the
/// engine itself ends a script whose budget is spent, which a test shows on the test's thread.
pub(crate) fn evaluate_jk(source: &str, budget: Budget) -> Result<String> {
    let function = JK_FUNCTION
        .captures(source)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str())
        .context("CNL jk script declares no callable function")?;
    let program = format!("\"use strict\";\n{source}\n{function}();");
    let runtime = Runtime::new()
        .map_err(|error| anyhow::anyhow!("create CNL JavaScript sandbox: {error}"))?;
    runtime.set_memory_limit(MAX_JS_HEAP);
    runtime.set_max_stack_size(MAX_JS_STACK);
    // Asked every `TICKS_PER_POLL` ticks; from the question that spends the budget, or from the
    // deadline on, the answer is "stop", and QuickJS throws an exception the script cannot catch.
    let polls_allowed = budget.ticks / TICKS_PER_POLL;
    let deadline = budget.deadline;
    let mut polls: u32 = 0;
    runtime.set_interrupt_handler(Some(Box::new(move || {
        polls = polls.saturating_add(1);
        polls >= polls_allowed || Instant::now() >= deadline
    })));
    // The language and nothing of the host: no `Performance` (a second clock) and no
    // `DOMException`, neither of which Boa's sandbox had.
    type Language = (
        intrinsic::Date,
        intrinsic::Eval,
        intrinsic::RegExpCompiler,
        intrinsic::RegExp,
        intrinsic::Json,
        intrinsic::Proxy,
        intrinsic::MapSet,
        intrinsic::TypedArrays,
        intrinsic::Promise,
        intrinsic::WeakRef,
    );
    let context = JsContext::custom::<Language>(&runtime)
        .map_err(|error| anyhow::anyhow!("create CNL JavaScript sandbox: {error}"))?;
    context.with(|ctx| -> Result<String> {
        let value: Value = ctx
            .eval(program)
            .catch(&ctx)
            .map_err(|error| anyhow::anyhow!("evaluate CNL jk script: {error}"))?;
        let Coerced(value) = Coerced::<String>::from_js(&ctx, value)
            .catch(&ctx)
            .map_err(|error| anyhow::anyhow!("convert CNL jk result: {error}"))?;
        if value.len() > 128 {
            bail!("CNL jk result exceeds its size limit");
        }
        Ok(value)
    })
}

fn decode_key(encoded: &str) -> Result<[u8; 16]> {
    let encoded = encoded.trim();
    if encoded.len() != 32
        || !encoded
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        bail!("CNL jk result is not a 128-bit hexadecimal key");
    }
    hex::decode(encoded)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid CNL key length"))
}
