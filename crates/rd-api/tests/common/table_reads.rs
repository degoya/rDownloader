//! The statements one request runs against the store, for the tests that hold a handler to
//! a number of reads (RD-1560-22).
//!
//! sqlx logs every statement as a `TRACE` event of the target `sqlx::query`, on the thread of
//! the connection that runs it and inside the span its caller was in. A process-wide
//! subscriber sees them all, and the ones inside a probe's span are the request's: the
//! scheduler and the other services of the harness read beside it, outside that span, and are
//! not counted. Installed once per test process; tests sharing a process count under spans of
//! their own.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use tracing::Instrument;
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt},
    registry::LookupSpan,
};

/// The name of the span a counted request runs in.
const PROBE: &str = "rd_test_read_probe";

/// What every probe recorded so far, by the id of its span.
fn recorded() -> &'static Mutex<HashMap<u64, Vec<String>>> {
    static RECORDED: OnceLock<Mutex<HashMap<u64, Vec<String>>>> = OnceLock::new();
    RECORDED.get_or_init(Default::default)
}

/// While [`statements_of_everyone`] runs: every statement of the process, in a span or not.
static EVERYONE: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// The process-wide subscriber; a second call finds it installed.
fn install() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Recorder))
            .expect("no other global subscriber in an rd-api test process");
    });
}

/// The statements `future` ran, in the order they finished.
pub async fn statements_of<F: std::future::Future>(future: F) -> (F::Output, Statements) {
    install();
    let span = tracing::info_span!("rd_test_read_probe");
    let id = span.id().expect("the probe span is recorded").into_u64();
    let output = future.instrument(span.clone()).await;
    let statements = recorded()
        .lock()
        .expect("statements")
        .remove(&id)
        .unwrap_or_default();
    drop(span);
    (output, Statements(statements))
}

/// Every statement the process ran while `future` did, the database writer's among them: the
/// writer is a task of its own, outside the span [`statements_of`] counts under. The other
/// services' statements are in it too, so a caller counts one statement by its text. One at a
/// time in a process.
pub async fn statements_of_everyone<F: std::future::Future>(future: F) -> (F::Output, Statements) {
    install();
    *EVERYONE.lock().expect("statements") = Some(Vec::new());
    let output = future.await;
    let statements = EVERYONE.lock().expect("statements").take();
    (output, Statements(statements.unwrap_or_default()))
}

/// The SQL of one request's statements, whitespace collapsed.
#[derive(Debug)]
pub struct Statements(pub Vec<String>);

impl Statements {
    /// The reads among them.
    pub fn selects(&self) -> usize {
        self.0
            .iter()
            .filter(|sql| sql.to_ascii_lowercase().starts_with("select"))
            .count()
    }

    /// The reads of `table` as a whole: from it, without a `WHERE`. `downloads` counts the
    /// queue's list (which joins `packages`); `packages` counts the package list only.
    pub fn whole_table(&self, table: &str) -> usize {
        let from = format!(" from {table} ");
        self.0
            .iter()
            .map(|sql| format!("{} ", sql.to_ascii_lowercase()))
            .filter(|sql| sql.starts_with("select") && sql.contains(&from))
            .filter(|sql| !sql.contains(" where "))
            .count()
    }
}

struct Recorder;

impl<S> Layer<S> for Recorder
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &tracing::Event<'_>, context: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let mut sql = Sql::default();
        event.record(&mut sql);
        // sqlx puts a short statement in `summary` alone and a longer one in `db.statement`.
        let text = if sql.statement.trim().is_empty() {
            sql.summary
        } else {
            sql.statement
        };
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(everyone) = EVERYONE.lock().expect("statements").as_mut() {
            everyone.push(text.clone());
        }
        let Some(scope) = context.event_scope(event) else {
            return;
        };
        let Some(probe) = scope.from_root().find(|span| span.name() == PROBE) else {
            return;
        };
        recorded()
            .lock()
            .expect("statements")
            .entry(probe.id().into_u64())
            .or_default()
            .push(text);
    }
}

#[derive(Default)]
struct Sql {
    summary: String,
    statement: String,
}

impl tracing::field::Visit for Sql {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "summary" => value.clone_into(&mut self.summary),
            "db.statement" => value.clone_into(&mut self.statement),
            _ => {}
        }
    }

    // Both fields are strings, which reach `record_str`.
    fn record_debug(&mut self, _field: &tracing::field::Field, _value: &dyn std::fmt::Debug) {}
}
