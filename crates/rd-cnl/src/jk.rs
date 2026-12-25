//! The Click'n'Load key: read straight out of the `jk` field, or evaluated from its script in
//! a bounded sandbox. The agent and the service run it; the browser extension never does
//! (RD-1260-10).
//!
//! The usual forms -- the bare key, or a function whose one statement returns it as a literal --
//! are read here without running anything. Every other script is run, and then in a process of
//! its own ([`crate::evaluator`]), which calls [`evaluate_jk`].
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

use anyhow::{Result, bail};
use regex::Regex;
use rquickjs::{
    CatchResultExt, Coerced, Context as JsContext, FromJs, Runtime, Value,
    context::{EvalOptions, intrinsic},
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

/// A script that does nothing but return the key: one function without parameters, by itself or
/// assigned to a name, whose only statement returns a quoted literal of 32 hexadecimal digits.
///
/// The whole script has to match. A literal somewhere in a script says nothing by itself: the
/// script may reverse it, cut it, choose between two, or have it in a comment. Only here is it
/// certain that the literal is what the function returns. `return` and the literal stand on one
/// line, because a line break between them ends the statement.
static PLAIN_SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:(?:var|let|const)(?-u:\s)+[A-Za-z_$][A-Za-z0-9_$]*(?-u:\s)*=(?-u:\s)*)?",
        r"function(?:(?-u:\s)+[A-Za-z_$][A-Za-z0-9_$]*)?(?-u:\s)*\((?-u:\s)*\)(?-u:\s)*",
        r#"\{(?-u:\s)*return[ \t]*(?:'([0-9a-fA-F]{32})'|"([0-9a-fA-F]{32})")"#,
        r"(?-u:\s)*;?(?-u:\s)*\}(?-u:\s)*;?$",
    ))
    .expect("static CNL plain script regex")
});

/// A function a `jk` script declares, or assigns to a name: `function f(`, `var f = function(`,
/// `f = () =>`. A method (`o.f = function(`) is none, since its name alone calls nothing; the name
/// a function expression has of its own is skipped, since only the function itself knows it.
///
/// `LazyLock` for the same reason as [`PLAIN_SCRIPT`] and as `rd_collector::links::URL_PATTERN`:
/// this sits in the request path, and recompiling a regex per request is work a caller gets to
/// ask for for free.
static JK_FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?:^|[^A-Za-z0-9_$.])([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*",
        r"(?:function(?:\s+[A-Za-z_$][A-Za-z0-9_$]*)?\s*\(",
        r"|(?:\([^()]*\)|[A-Za-z_$][A-Za-z0-9_$]*)\s*=>)",
        r"|function\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\(",
    ))
    .expect("static CNL jk regex")
});

/// Reads the key straight out of the `jk` field, when the field is the key itself or a
/// [`PLAIN_SCRIPT`]. `None` for every other script: it has to be evaluated.
pub(crate) fn extract_static_key(source: &str) -> Result<Option<[u8; 16]>> {
    let trimmed = source.trim();
    // The `key` form: the field is the key, nothing else.
    if trimmed.len() == 32 && trimmed.chars().all(|value| value.is_ascii_hexdigit()) {
        return decode_key(trimmed).map(Some);
    }
    PLAIN_SCRIPT
        .captures(trimmed)
        .and_then(|captures| captures.get(1).or_else(|| captures.get(2)))
        .map(|literal| decode_key(literal.as_str()))
        .transpose()
}

/// The functions of `source` that may be the one returning the key, the likeliest first: `f`, the
/// name the format gives it; the first one declared; the first one assigned to a name.
/// [`evaluate_jk`] calls the first of them the script itself knows by its name.
pub(crate) fn callable(source: &str) -> Result<Vec<&str>> {
    let mut declared = None;
    let mut assigned = None;
    for captures in JK_FUNCTION.captures_iter(source) {
        if let Some(name) = captures.get(1) {
            assigned.get_or_insert(name.as_str());
        } else if let Some(name) = captures.get(2) {
            declared.get_or_insert(name.as_str());
        }
    }
    if declared.is_none() && assigned.is_none() {
        bail!("CNL jk script has no callable function");
    }
    Ok(std::iter::once("f")
        .chain(declared)
        .chain(assigned)
        .collect())
}

/// Evaluates a `jk` script under `budget` on the calling thread and answers what its function
/// returned, as a string. The engine itself ends a script whose budget is spent, except inside a
/// built-in function; [`crate::evaluator`] runs this in a process that ends at its deadline.
pub(crate) fn evaluate_jk(source: &str, budget: Budget) -> Result<String> {
    // The script itself is asked for each: one that only another function knows is not meant.
    let call: String = callable(source)?
        .into_iter()
        .map(|name| format!("typeof {name} === 'function' ? {name}() : "))
        .collect();
    let program = format!("{source}\n{call}undefined;");
    // As a page's own script runs, which may set a name it never declared.
    let mut options = EvalOptions::default();
    options.strict = false;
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
            .eval_with_options(program, options)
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
