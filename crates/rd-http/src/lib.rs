//! Resumable HTTP download engine.

#![warn(unreachable_pub)]

mod account_gate;
mod address_guard;
mod client;
mod client_pool;
mod client_renewal;
mod connect_target;
mod cookies;
mod deadlines;
mod engine;
mod hostlimit;
mod multisource;
mod pace;
mod peek;
mod pinned_proxy;
mod plan;
mod probe;
mod query_credential;
mod range_source;
mod redirect;
mod sniff;
mod tls;
mod transform;
mod tunnel_refusal;
mod wind_down;

/// The fixtures of a test behind a proxy, for this crate's tests and, with the feature
/// `test-support`, for those of the crates that pin through it (RD-1330-01).
#[cfg(any(test, feature = "test-support"))]
#[path = "pinned_proxy_test_support.rs"]
pub mod test_support;

pub use account_gate::{
    AccountConnectionsReport, AccountGate, AccountGates, CONNECTIONS_FULL_CODE, StartingFile,
};
pub use address_guard::{
    AddressPolicy, AddressRefused, AddressScope, GuardedResolver, HostLookup, LookupFuture,
    SystemLookup, TargetRefusal, address_scope, check_target, connect_addresses, is_refusal,
    literal_address, refusal_in, socket_addresses,
};
pub use client::{CLIENT_CONNECT_TIMEOUT, ClientPurpose, client_builder};
pub use client_pool::{
    AuthMaterial, ClientContext, ClientKey, ClientPool, NetworkDefaults, ProxyCredentials,
    SharedNetworkDefaults,
};
pub use client_renewal::{ClientRenewal, TransferClient};
pub use cookies::{
    CookieDomainRefused, CookieScope, earliest_expiry, import_cookie_jar, import_into,
};
pub use engine::{
    CheckpointSink, DownloadEngine, DownloadOutcome, DownloadRequest, HttpDownloadError,
    LOCAL_IO_CODE, ReplayPayload, TransformPlan,
};
pub use hostlimit::{DEFAULT_CONNECTIONS_PER_HOST, HostLimits, MAX_CONNECTIONS_PER_HOST};
pub use multisource::{MultiSourceRequest, SourceEndpoint, SourceLedger};
pub use pace::{
    FilePace, PaceBook, PaceConnection, PaceEvent, PaceEventKind, PaceHoster, PaceMinute,
    PaceReport, PaceRules, SlowReason,
};
pub use peek::peek_body_text;
pub use pinned_proxy::{
    CODE_NAME_UNRESOLVED, EnvironmentProxy, EnvironmentRoute, GatewayRoute, NameResolution,
    NameUnresolved, ToolGateway, check_before_request, name_unresolved, unresolved_failure,
    with_proxy, with_proxy_lookup,
};
pub use plan::{ChunkSpec, chunks_aligned, plan_aligned_chunks, plan_chunks};
pub use probe::{
    ConditionalBody, FetchedDocument, ProbeResult, UnfollowedRedirect, VerbatimBody,
    contradicts_announced_size, fetch_bytes, fetch_conditional, fetch_document,
    fetch_text_verbatim, probe, probe_with_credential, probe_with_headers,
};
pub use query_credential::{CODE_TOO_MANY_CONNECTIONS, QueryCredential};
pub use range_source::{RangeReader, RangeSource, RangeTransport};
pub use redirect::{RedirectGate, ReplayScope, is_approved, origin_of, with_redirect_gate};
pub use sniff::{SniffedBody, WholeAnswer, fetch_sniffed, probe_keeping_answer};
pub use tls::{
    client_config as tls_client_config, log_key_exchange, platform_trust_problem, tool_trust_bundle,
};
pub use transform::{MacWalker, ResumePlan, StreamTransform, TransformCheckpoint, plan_resume};
pub use tunnel_refusal::{CODE_TUNNEL_REFUSED, TunnelRefused, tunnel_failure, tunnel_refusal};
