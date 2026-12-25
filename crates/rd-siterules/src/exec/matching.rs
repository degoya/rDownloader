//! The search of a `regex` step (RD-1670-06): off the threads that serve everything else, held to
//! the run's time budget and to the number of values a run may hold.
//!
//! The run's clock is asked while the search is under way, not only between two steps, and the
//! search looks between two matches whether it is to stop. One search through a text is not
//! interrupted; it is bounded by the size of a page and of a compiled pattern.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use super::{MAX_VALUES, steps::first_capture, value::Value};
use crate::step::compile_pattern;

/// How often a search under way is held against the run's time budget.
const LOOK_AT_THE_CLOCK: Duration = Duration::from_millis(50);

/// Why a search ended without an answer.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SearchError {
    Pattern(String),
    /// The run's time was up.
    Time,
    /// More than [`MAX_VALUES`] matches.
    Values,
}

/// Tells the search to stop once nobody waits for its answer any more.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The first capture of `pattern` in each text of `value`, or with `all` that of every match, in
/// order. Ends once `time_is_up` says so.
pub(crate) async fn search(
    pattern: &str,
    value: Value,
    all: bool,
    time_is_up: impl Fn() -> bool,
) -> Result<Vec<String>, SearchError> {
    // Dropped with this future too: when the run is given up, and when its time is.
    let stop = StopOnDrop(Arc::new(AtomicBool::new(false)));
    let stopped = Arc::clone(&stop.0);
    let pattern = pattern.to_owned();
    let mut search = tokio::task::spawn_blocking(move || {
        matches(&pattern, &value, all, || stopped.load(Ordering::Relaxed))
    });
    loop {
        match tokio::time::timeout(LOOK_AT_THE_CLOCK, &mut search).await {
            Ok(Ok(found)) => return found,
            Ok(Err(error)) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            // The service is stopping.
            Ok(Err(_)) => return Err(SearchError::Time),
            Err(_) if time_is_up() => return Err(SearchError::Time),
            Err(_) => {}
        }
    }
}

fn matches(
    pattern: &str,
    value: &Value,
    all: bool,
    over: impl Fn() -> bool,
) -> Result<Vec<String>, SearchError> {
    let regex =
        compile_pattern(pattern).map_err(|error| SearchError::Pattern(error.to_string()))?;
    let mut found = Vec::new();
    for text in value.iter() {
        let limit = if all { usize::MAX } else { 1 };
        for captures in regex.captures_iter(text).take(limit) {
            if over() {
                return Err(SearchError::Time);
            }
            if found.len() == MAX_VALUES {
                return Err(SearchError::Values);
            }
            found.extend(first_capture(captures));
        }
        if over() {
            return Err(SearchError::Time);
        }
    }
    Ok(found)
}
