//! UPnP port forwarding on a machine without a platform CA store (RD-1500-01).
//!
//! UPnP talks to the router in plain HTTP (SSDP, then SOAP) and needs no certificate. Yet
//! `librqbit-upnp` 9.1.0 builds its HTTP client with `reqwest::Client::new()`, which reads the
//! platform trust store and panics when it holds no certificate — a container without
//! `ca-certificates`. The panic happened in a Tokio task of its own: the service ran on, the
//! mapping silently never came, and the log carried a panic trace. On such a machine the
//! session is now built without UPnP, the log says so once, and the port test names the
//! forwarding as requested but skipped, with the reason. Once librqbit builds that client
//! without the platform store, this module goes away again.

use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::ServiceInner;

/// Says why the platform trust store cannot verify a server, or `None` when it can:
/// [`rd_http::platform_trust_problem`] in the service, a fixed answer in tests.
pub(crate) type TrustProbe = fn() -> Option<&'static str>;

/// The stable code of a forwarding skipped for want of a CA store, translated by the interface
/// as `server.codes.<code>`.
pub const UPNP_SKIPPED_NO_CA_STORE: &str = "torrent.upnp_no_ca_store";

/// UPnP port forwarding that was requested but left out of the session.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub struct TorrentUpnpSkipped {
    /// Stable code of the reason; `torrent.upnp_no_ca_store` is the only one so far.
    pub code: String,
    /// The platform's own account of the problem, in English and untranslated.
    pub detail: String,
}

/// What became of a UPnP request: `None` when it was not made or the session asks the router,
/// else why it was left out.
pub(crate) fn skipped(requested: bool, probe: TrustProbe) -> Option<TorrentUpnpSkipped> {
    if !requested {
        return None;
    }
    probe().map(|problem| TorrentUpnpSkipped {
        code: UPNP_SKIPPED_NO_CA_STORE.to_owned(),
        detail: problem.to_owned(),
    })
}

/// Whether the session about to be built asks the router for a mapping. A request left out is
/// named in the log once per service, not at every rebuild.
pub(crate) fn forwarding(inner: &ServiceInner, requested: bool) -> bool {
    let Some(skip) = skipped(requested, inner.trust_probe) else {
        return requested;
    };
    if !inner.upnp_skip_logged.swap(true, Ordering::SeqCst) {
        tracing::warn!(
            reason = %skip.detail,
            "UPnP port forwarding is switched on but skipped: the system has no CA \
             certificates, and the UPnP library cannot start without them although it speaks \
             plain HTTP to the router; forward the listen port on the router by hand"
        );
    }
    false
}

#[cfg(test)]
#[path = "upnp_tests.rs"]
mod tests;
