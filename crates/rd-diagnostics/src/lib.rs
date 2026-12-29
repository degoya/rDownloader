//! Structured log capture and the diagnostic bundle (RD-110-02).
//!
//! Three things, each in its own module:
//!
//! * [`capture`] — the `tracing` layer that turns an event into a [`rd_db::NewLogRecord`],
//!   redacts it through `rd_core::redact_text` **before** it leaves the layer, and hands it to
//!   a bounded channel without ever blocking the thread that logged.
//! * [`sink`] — the task that drains that channel into the database in batches and keeps the
//!   store within the retention a person configured, deleting in bounded steps so a queue
//!   mutation never waits behind a sweep.
//! * [`bundle`] — the inventory a person approves and the deterministic archive built from it.
//! * [`config_scrub`] — what `configuration.json` keeps of the settings: no value of a field named
//!   like a credential, an address down to its host, an upload target down to its name.
//! * [`activity`] — its `notifications.json` and `queue.json`: rules, deliveries and package
//!   states by id, state and count, never by name (RD-1291-04).
//! * [`log_scrub`] — what `recent-errors.json` keeps of a record: allowlisted fields, texts
//!   scrubbed of file, server and subscription names, message ids, URLs and paths, and the
//!   counts the preview shows (RD-1590-15).
//! * [`log_export`] — the log as a text file and a single entry to copy, both through
//!   [`log_scrub`] as well (RD-1730-08).
//! * [`notes`] — the codes that carry every line a person reads about the bundle, and the
//!   English rendering the archive keeps for a reader outside the application.
//! * [`console()`] — the writer of the plain lines on standard error, which quotes no archive
//!   password either (RD-1640-03).
//! * [`log_filter`] — the filter in front of all of it: the level from the settings, an area on
//!   debug for a while, `RUST_LOG` when set, swapped while the service runs (RD-1260-12).
//! * [`trace_layer`] and [`otlp`] — the optional trace export (RD-110-03): a second layer
//!   that builds an OTLP span from any span carrying a trace context, and the task that
//!   posts batches of them. Off by default, never blocking, never retrying.
//!
//! A leaf crate on purpose: the binary installs the layer before it knows whether the database
//! will open, so this must not pull the rest of the application in. The system checks the
//! bundle carries are collected in `rd-api`, which already links every crate they need; this
//! crate only knows their shape ([`checks`]).

#![warn(unreachable_pub)]

pub mod activity;
pub mod bundle;
pub mod capture;
pub mod checks;
pub mod config_scrub;
mod console;
mod ipv6_scrub;
pub mod log_export;
pub mod log_filter;
pub mod log_scrub;
pub mod notes;
pub mod otlp;
pub mod sink;
pub(crate) mod text_scrub;
pub mod trace_layer;

pub use bundle::{BuiltBundle, BundleInput, Inventory, InventoryEntry, Manifest};
pub use capture::{CaptureSnapshot, LogCaptureLayer, LogStream, install, snapshot};
pub use checks::{Check, CheckStatus};
pub use console::{Console, console};
pub use notes::Note;
pub use otlp::{ExportSnapshot, SpanRecord, SpanSink, SpanStream};
pub use trace_layer::TraceExportLayer;
