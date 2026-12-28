//! rd-db integration tests: the stores, the migrations and the backups, against a real database.
//!
//! One test binary, each former test file a module of it (RD-1120-08, the RD-150-10 pattern of
//! `rd-api`): 31 binaries linked the same crate for tests that open a database each. The three
//! crash binaries, `archive_password_crash`, `download_history_crash` and
//! `automation_reset_crash` (RD-1280-01), stay alone beside it —
//! `scripts/lib/crash-matrix.list` runs them by name with the `failpoints` feature on.

mod audit_store;
mod backup_ledger;
mod category_defaults;
mod collisions;
mod config_events;
mod data_reset;
mod database_growth;
mod download_history;
mod download_sources;
mod event_retention;
mod fixtures;
mod full_backup;
mod full_backup_coverage;
mod history_search_cost;
mod indexers;
mod log_store;
mod migration_checksums;
mod migration_forward;
mod nzb_history;
mod oauth_flows;
mod object_storage;
mod package_outcome_events;
mod package_reset;
mod plugin_repositories;
mod remote_jobs;
mod secret_fragment;
mod sessions;
mod settings_backup;
mod settings_import_categories;
mod settings_import_children;
mod shared_folders;
mod site_rule_checks;
mod site_rules;
mod storage_root_defaults;
mod subscription_cleared_history;
mod subscription_events;
mod subscription_filters;
mod subscription_git_release;
mod subscription_known_items;
mod transform_key;
mod usenet_quota_import;
mod vault_references;
