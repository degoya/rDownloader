//! How links get in (RD-160-06): the LinkGrabber and its enqueue path, containers, NZB and
//! capture uploads, captchas, site rules, subscriptions, livestream channels and schedules, the
//! LinkFilter rules, and the area bundle that carries them.

#![warn(unreachable_pub)]

pub mod area_backup;
pub mod candidate_handlers;
pub mod captcha_handlers;
pub mod capture_click_and_load;
pub mod capture_fetch;
pub mod capture_file;
pub mod capture_linkgrabber;
mod capture_notice;
pub mod capture_sanitize;
mod click_and_load_autostart;
pub mod collector_crawl_verdict;
pub mod collector_enqueue;
pub mod collector_handlers;
pub mod collector_source_sets;
mod container_enqueue;
pub mod container_handlers;
pub mod history_readd_handlers;
pub mod hotfolder_autostart;
pub mod indexer_handlers;
pub mod indexer_search;
pub mod link_filter_handlers;
pub mod link_filter_input;
pub mod nzb_handlers;
pub mod nzb_zip;
pub mod regex_tester;
pub mod remote_listing_handlers;
pub mod single_reads;
pub mod site_rule_picks;
pub mod site_rule_picks_dto;
pub mod site_rules_dto;
pub mod site_rules_handlers;
pub mod site_rules_service;
mod stored_password;
pub mod stream_handlers;
pub mod stream_schedule_handlers;
pub mod subscription_autoqueue;
pub mod subscription_handlers;
pub mod torrent_import;

// The modules of the crates below, at this crate's root, so that a module here names them as
// `crate::…` exactly as it did while the HTTP surface was one crate (RD-160-06).
use rd_api_core::{
    ApiError, AppState, audit, auth, automation_input, collector_exclusions, collector_intake,
    config_fields, container_upload, destination, dlc_import, dto, error, error_codes, hosters,
    link_check_probe, postprocess_handlers, settings_store, stream_monitor, subscription_service,
    torrent_intake,
};
