//! NZB segment transport, yEnc decoding and server fallback.

#![warn(unreachable_pub)]

mod assembly_resume;
mod bounds;
mod checkpoints;
mod config;
mod connections;
mod error;
mod health;
mod hopeless;
mod name_deviations;
mod nntp;
mod nzb_reads;
mod parallel;
mod placing;
mod pool;
mod runner;
mod traffic;
mod worker;
mod yenc;

#[cfg(test)]
mod assembly_resume_tests;
#[cfg(test)]
mod bandwidth_wait_tests;
#[cfg(test)]
mod bounds_tests;
#[cfg(test)]
mod collision_tests;
#[cfg(test)]
mod connections_tests;
#[cfg(all(test, feature = "failpoints"))]
mod crash_restart_tests;
#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod hopeless_tests;
#[cfg(test)]
mod idle_tests;
#[cfg(all(test, target_os = "linux"))]
mod last_write_tests;
#[cfg(test)]
mod login_tests;
#[cfg(test)]
mod nntp_line_tests;
#[cfg(test)]
mod nzb_reads_tests;
#[cfg(test)]
mod out_of_order_tests;
#[cfg(test)]
mod parallel_tests;
#[cfg(test)]
mod pipelining_tests;
#[cfg(test)]
mod pool_tests;
#[cfg(test)]
mod resume_after_crash_tests;
#[cfg(test)]
mod server_fallback_tests;
// The fixture is the tests' and, with the feature `bench`, the measurements' (RD-1280-22);
// outside the tests most of it is unused.
#[cfg(any(test, feature = "bench"))]
#[cfg_attr(not(test), allow(dead_code))]
mod test_support;
#[cfg(any(test, feature = "bench"))]
#[doc(hidden)]
pub mod throughput_bench;
#[cfg(all(test, feature = "failpoints"))]
mod traffic_crash_tests;
#[cfg(test)]
mod traffic_tests;
#[cfg(test)]
mod transient_tests;
#[cfg(test)]
mod worker_tests;
#[cfg(test)]
mod yenc_proptests;

pub use config::{
    OrderedServers, connection_fingerprint, order_by_quota, server_config_with_ca, servers_by_quota,
};
pub use error::{NntpConnectTimeout, NntpStatusError, nntp_connect_timed_out, nntp_status};
pub use nntp::{NntpClient, NntpServerConfig, Socks5Proxy};
pub use pool::{FetchError, NntpPool, PooledArticle};
pub use runner::{UsenetRunner, UsenetRunnerConfig};
pub use traffic::{FLUSH_INTERVAL, TrafficFlusher, UsenetTraffic};
pub use worker::LOGIN_REFUSED_CODE;
pub use yenc::{DecodedArticle, YencMetadata, decode_yenc};
