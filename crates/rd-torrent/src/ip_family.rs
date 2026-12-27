//! A system without IPv6 (RD-1700-01, GitHub issue #61).
//!
//! librqbit listens on `[::]`, which takes IPv4 peers too. A kernel started with
//! `ipv6.disable=1` cannot create such a socket at all, and the session did not start: the
//! listener, uTP and the DHT each ended it, and so did the socket for UDP trackers, which our
//! copy of the tracker client opens over IPv4 there. On such a system the session is built for
//! IPv4 alone. Local peer discovery goes without: librqbit opens its socket on `[::]` only.
//!
//! Only that one error counts. IPv6 that is there without an address still opens the socket and
//! changes nothing, and a port in use or a missing permission stays the engine's to report.

use std::sync::atomic::Ordering;

use librqbit::{ListenerOptions, SessionOptions};

use crate::ServiceInner;

/// Says whether the system has IPv6: [`ipv6_available`] in the service, a fixed answer in tests.
pub(crate) type Ipv6Probe = fn() -> bool;

/// Whether the system can create an IPv6 socket. Nothing is bound or sent.
pub(crate) fn ipv6_available() -> bool {
    match tokio::net::TcpSocket::new_v6() {
        Ok(_) => true,
        Err(error) => !librqbit_tracker_comms::address_family_missing(&error),
    }
}

/// Keeps the session about to be built to IPv4 when the system has nothing else. Said in the
/// log once per service, not at every rebuild.
pub(crate) fn settle(
    inner: &ServiceInner,
    options: &mut SessionOptions,
    listen: &mut ListenerOptions,
) {
    if (inner.ipv6_probe)() {
        return;
    }
    if !inner.ipv6_missing_logged.swap(true, Ordering::SeqCst) {
        tracing::info!(
            "this system has no IPv6: torrents use IPv4 only, and local peer discovery is off"
        );
    }
    ipv4_only(options, listen);
}

fn ipv4_only(options: &mut SessionOptions, listen: &mut ListenerOptions) {
    // The DHT's socket, and no attempt to reach a peer over IPv6.
    options.ipv4_only = true;
    options.disable_local_service_discovery = true;
    // The listener reads its own switch and then turns `[::]` into `0.0.0.0`.
    listen.ipv4_only = true;
}

#[cfg(test)]
#[path = "ip_family_tests.rs"]
mod tests;
