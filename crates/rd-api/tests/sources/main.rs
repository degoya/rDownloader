//! rd-api integration tests: other programs and polled sources: the qBittorrent, SABnzbd, aria2 and *arr interfaces, feeds, indexers, subscriptions, git releases and stream schedules.
//!
//! One test binary per subject, each suite a module of it (RD-150-10). Every binary links the
//! whole service, and one binary per file meant 57 links of ~550 MB each. A new suite is a
//! module here and a row in `scripts/lib/rd-api-tests.map`, which selects suites by these
//! module names.

#[path = "../common/mod.rs"]
mod common;

mod compat_aria2;
mod compat_arr;
mod compat_arr_live;
mod compat_outcomes;
mod compat_qbittorrent;
mod compat_removal;
mod compat_sabnzbd;
mod compat_shared_category;
mod compat_upload_limits;
mod feeds;
mod git_releases;
mod indexer_search;
mod indexers;
mod stream_channels;
mod stream_schedules;
mod subscriptions;
mod torznab_search;
