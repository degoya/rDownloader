//! rd-api integration tests: what comes in: capture, the LinkGrabber, containers, mirrors, replays, torrents and NZBs.
//!
//! One test binary per subject, each suite a module of it (RD-150-10). Every binary links the
//! whole service, and one binary per file meant 57 links of ~550 MB each. A new suite is a
//! module here and a row in `scripts/lib/rd-api-tests.map`, which selects suites by these
//! module names.

#[path = "../common/mod.rs"]
mod common;

mod address_rule;
mod candidate_routes;
mod captcha;
mod capture_boundary;
mod capture_click_and_load;
mod capture_container;
mod capture_fetch_network;
mod capture_file;
mod capture_intake;
mod capture_pick;
mod check_auth_profile;
mod check_without_account;
mod click_and_load_autostart;
mod collector_enqueue_flag;
mod collector_pages;
mod collector_picks;
mod collector_remote_job;
mod collector_remote_job_unchecked;
mod container_json;
mod containers;
mod dlc;
mod dlc_link_counts;
mod enqueue_cancellation;
mod event_resume;
mod hotfolder_autostart;
mod hotfolder_poll;
mod indexer_grabs;
mod input_limits;
mod link_check_deadline;
mod link_filter_order;
mod link_filter_patterns;
mod media_manifest;
mod mirrors;
mod multihoster_check;
mod nzb_duplicate;
mod nzb_name_passwords;
mod nzb_paused;
mod nzb_remote_job;
mod package_names;
mod replay_consent;
mod replay_restart;
mod source_sets;
mod subscription_reach;
mod subscription_remote_job;
mod torrent;
mod torrent_local_trackers;
mod torrent_resolve;
