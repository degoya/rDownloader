// Changed by rDownloader (RD-1620-15), see `PATCHES.md`.

mod announce_guard;
mod tracker_comms;
mod tracker_comms_http;
mod tracker_comms_udp;

pub use announce_guard::{
    AnnounceGuard, DEFAULT_MAX_BYTES, DEFAULT_TIMEOUT, set_announce_guard,
};
pub use tracker_comms::*;
pub use tracker_comms_udp::UdpTrackerClient;
