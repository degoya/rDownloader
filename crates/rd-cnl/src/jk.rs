//! The Click'n'Load key: read straight out of the `jk` field, or evaluated from its script in
//! a bounded sandbox. The agent and the service run it; the browser extension never does
//! (RD-1260-10).
//!
//! The usual forms -- the bare key, or a script with one quoted literal in it -- are read here
//! without running anything. Only a script that puts its key together is run, and then in a
//! process of its own ([`crate::evaluator`]), which calls [`evaluate_jk`].
//!
//! **The sandbox** is QuickJS-NG through `rquickjs`, the engine MCP Code Mode runs in as well
//! (RD-1560-38; `rd-api-mcp`'s `code_mode::engine`). It replaced Boa, which had no interrupt
//! hook. The limits Boa held are kept, each in the form QuickJS offers:
//!
//! - Boa's instruction budget (100 000) and loop budget (10 000 iterations) are a work budget
//!   ([`MAX_JS_TICKS`]): QuickJS counts a tick for every backward jump and every call and asks
//!   the interrupt handler every [`TICKS_PER_POLL`] ticks; the handler refuses once the budget is
//!   spent, and the exception it causes cannot be caught by the script.
//! - The same handler refuses once the deadline has passed. Built-in functions work without
//!   asking it, so this alone does not bound a script's time: the process around it does.
//! - Boa's recursion and stack limits are the engine's stack limit ([`MAX_JS_STACK`]): deep
//!   recursion is a `RangeError`, never an overflow of the thread's stack.
//! - New beside them: a heap limit ([`MAX_JS_HEAP`]), above which an allocation is an exception.
//!
//! The language is the same as Boa's: the standard built-ins, no host. No `console`, no timers,
//! no `performance`, no module loader, no `quickjs-libc`; `Atomics.wait` refuses to block, as
//! QuickJS's runtime does unless it is told otherwise (Boa's `can_block(false)`).

use std::{sync::LazyLock, time::Instant};

use anyhow::{Context, Result, bail};
use regex::Regex;
use rquickjs::{
    CatchResultExt, Coerced, Context as JsContext, FromJs, Runtime, Value, context::intrinsic,
};

/// The longest script that is evaluated.
pub(crate) const MAX_JK_BYTES: usize = 32 * 1024;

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

/// The part of the calling thread's stack QuickJS may use for the script's own recursion and
/// for parsing it; a process's main thread has at least four times that everywhere.
const MAX_JS_STACK: usize = 256 * 1024;

/// What one evaluation may spend: ticks and time, whichever runs out first.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budget {
    pub(crate) ticks: u32,
    pub(crate) deadline: Instant,
}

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

/// The name of the function `source` declares first: the one that is called.
pub(crate) fn callable(source: &str) -> Result<&str> {
    JK_FUNCTION
        .captures(source)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str())
        .context("CNL jk script declares no callable function")
}

/// Evaluates a `jk` script under `budget` on the calling thread and answers what its function
/// returned, as a string. The engine itself ends a script whose budget is spent, except inside a
/// built-in function; [`crate::evaluator`] runs this in a process that ends at its deadline.
pub(crate) fn evaluate_jk(source: &str, budget: Budget) -> Result<String> {
    let function = callable(source)?;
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

pub(crate) fn decode_key(encoded: &str) -> Result<[u8; 16]> {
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
