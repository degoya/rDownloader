//! rd-api integration tests: the queue and its limits: order, removal, categories, storage, bandwidth, power and reconnects, and the download history.
//!
//! One test binary per subject, each suite a module of it (RD-150-10). Every binary links the
//! whole service, and one binary per file meant 57 links of ~550 MB each. A new suite is a
//! module here and a row in `scripts/lib/rd-api-tests.map`, which selects suites by these
//! module names.

#[path = "../common/mod.rs"]
mod common;

mod archive_password_answers;
mod archive_password_names;
mod archive_password_scope;
mod auto_remove;
mod auto_remove_now;
mod bandwidth;
mod bandwidth_manual;
mod bulk_filter;
mod bulk_pause;
mod capture_agent_settings;
mod capture_game_mode;
mod capture_queue;
mod category_move_and_reset;
mod clear_list;
mod collisions;
mod download_list;
mod download_pause;
mod export_reads;
mod history;
mod idempotency_key;
mod package_delete;
mod package_download_window;
mod package_export;
mod package_export_nzb;
mod package_extract;
mod package_reset;
mod package_start_after;
mod power;
mod queue_list_reads;
mod queue_pause;
mod queue_search;
mod reconnect;
mod remote_job_discard;
mod remote_jobs_clear;
mod reorder;
mod reresolve_now;
mod service_switches;
mod single_reads;
mod stop_mark;
mod storage_capacity;
mod storage_clear;
mod storage_roots;
mod unique_names;
mod unreadable_secrets;
mod usenet_connections;
mod usenet_import;
