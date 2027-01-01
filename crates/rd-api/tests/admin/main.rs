//! rd-api integration tests: running the installation: backups, reset, diagnostics, metrics, tools, plugins, site rules, notifications and automations.
//!
//! One test binary per subject, each suite a module of it (RD-150-10). Every binary links the
//! whole service, and one binary per file meant 57 links of ~550 MB each. A new suite is a
//! module here and a row in `scripts/lib/rd-api-tests.map`, which selects suites by these
//! module names.

#[path = "../common/mod.rs"]
mod common;

mod account_import;
mod accounts;
mod archive_password_backup;
mod archive_password_canary;
mod area_backup;
mod automation_dry_run;
mod automation_schedule;
mod automation_triggers;
mod automation_version_reset;
mod automations;
mod backup_destinations;
mod backup_remote;
mod canaries;
mod capture_server_update;
mod category_import;
mod category_rules;
mod data_reset;
mod diagnostics;
mod diagnostics_contents;
mod full_backup;
mod full_restore;
mod full_restore_everything;
mod hoster_speed;
mod hotfolders;
mod interface_appearance;
mod log_level;
mod malware_scanner;
mod managed_tools;
mod metrics;
mod notification_activity;
mod notification_burst_templates;
mod notification_counts;
mod notification_language;
mod notification_package_path;
mod notification_templates;
mod notifications;
mod notifications_executable;
mod object_storage_profiles;
mod plugin_auto_removal;
mod plugin_auto_updates;
mod plugin_bundled;
mod plugin_bundled_removal;
mod plugin_bundled_repository;
mod plugin_enabled;
mod plugin_lazy_executions;
mod plugin_repositories;
mod plugin_superseded;
mod plugin_trust;
mod plugin_update_claims;
mod plugin_versions;
mod protected_roots;
mod queue_moments;
mod restart;
mod restart_refused;
mod restore_step_up;
mod restore_user_files;
mod routing_backup;
mod secret_hosts;
mod service_lifecycle;
mod settings_backup;
mod settings_backup_usenet_quota;
mod settings_patch;
mod setup_restore;
#[cfg(windows)]
mod setup_restore_shares;
mod site_rule_exchange;
mod site_rule_origin;
mod site_rules;
mod ssh_host_keys;
mod subscription_reach_backup;
mod system_cleanup;
mod transfer_query;
mod update_auto_install;
mod update_request;
mod updates;
mod web_push;
