//! Hierarchical byte-per-second limiters.
//!
//! A transfer acquires its bytes from every bucket that applies to it — the global one plus
//! the protocol, host, account, category and package buckets of its scope. Because each
//! bucket in the chain has to release the bytes, the strictest applicable limit wins without
//! anyone having to compute a minimum, and [`LimiterRegistry::binding_limit`] can still name
//! which one it was.
//!
//! A package's own limit (RD-1100-01) is the narrowest bucket of all. It is not part of a
//! profile — the package editor sets it — so a profile switch leaves it alone; the scheduler
//! replaces the whole set from the database on every reload instead.
//!
//! Uploads (RD-150-15) have a chain of their own: the hand-set upload limit and the active
//! profile's, and nothing scoped — a protocol, host or category bucket describes where a
//! download comes from, not where a finished package goes.
//!
//! A bucket hands its bytes out in pieces of at most [`PIECE_BYTES`], one piece per turn, and
//! the turns go in the order they were asked for (RD-1270-25). A request as large as the
//! bucket used to wait for the bucket to be full, which a stream of small requests beside it —
//! HTTP pacing every network read — never let happen: a Usenet article of 700 KB waited for
//! minutes at 0 B/s. Taken in pieces from a fair queue, a large request is served piece by
//! piece between the small ones; the rate is still the bucket's, since every byte passes it.

use std::{
    collections::HashMap,
    num::NonZeroU32,
    sync::{Arc, RwLock},
};

use anyhow::{Context, Result};
use governor::{DefaultDirectRateLimiter, Quota, RateLimiter};
use rd_core::PackageId;

use crate::scope::{LimitScope, LimitSource, TransferScope};

/// The most bytes one turn at a bucket hands out; never more than the bucket holds.
const PIECE_BYTES: u32 = 64 * 1024;

#[derive(Clone, Debug)]
struct ActiveLimit {
    limiter: Arc<DefaultDirectRateLimiter>,
    capacity: u32,
    /// The queue of turns: Tokio's mutex is fair, so whoever asked first is served first.
    turns: Arc<tokio::sync::Mutex<()>>,
}

/// A cloneable limiter whose quota can be replaced while transfers are active.
#[derive(Clone, Debug, Default)]
pub struct BandwidthLimiter {
    inner: Arc<RwLock<Option<ActiveLimit>>>,
}

impl BandwidthLimiter {
    /// Creates a limiter. `None` or zero means unlimited.
    #[must_use]
    pub fn new(bytes_per_second: Option<u64>) -> Self {
        let limiter = Self::default();
        limiter.set_limit(bytes_per_second);
        limiter
    }

    /// Replaces the shared quota. `None` or zero switches to unlimited mode.
    ///
    /// The limit already in force changes nothing: a new bucket comes full, and the scheduler
    /// applies the profile's and the packages' limits again every fifteen seconds, which gave
    /// each of them another second's worth of bytes every time (RD-1730-07).
    pub fn set_limit(&self, bytes_per_second: Option<u64>) {
        let rate = bytes_per_second
            .and_then(|rate| NonZeroU32::new(u32::try_from(rate).unwrap_or(u32::MAX)));
        let mut inner = self
            .inner
            .write()
            .unwrap_or_else(|error| error.into_inner());
        if inner.as_ref().map(|limit| limit.capacity) == rate.map(NonZeroU32::get) {
            return;
        }
        *inner = rate.map(|rate| ActiveLimit {
            limiter: Arc::new(RateLimiter::direct(
                Quota::per_second(rate).allow_burst(rate),
            )),
            capacity: rate.get(),
            turns: Arc::default(),
        });
    }

    /// Returns the effective byte-per-second limit.
    #[must_use]
    pub fn limit(&self) -> Option<u64> {
        self.inner
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map(|limit| u64::from(limit.capacity))
    }

    fn active_limit(&self) -> Option<ActiveLimit> {
        self.inner
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Waits until the requested number of bytes may be consumed.
    ///
    /// Piece by piece, each in its turn; the limit is read again for every piece, so one
    /// changed or lifted meanwhile applies to the rest of the request.
    pub async fn acquire(&self, bytes: usize) -> Result<()> {
        let mut remaining = bytes as u64;
        while remaining > 0 {
            let Some(limit) = self.active_limit() else {
                return Ok(());
            };
            let piece = remaining.min(u64::from(PIECE_BYTES.min(limit.capacity))) as u32;
            let piece = NonZeroU32::new(piece).context("zero bandwidth piece")?;
            {
                // Held while the piece is waited for: a turn that only queued for the bucket
                // and then raced the others for it would starve the large ones again.
                let _turn = limit.turns.lock().await;
                limit
                    .limiter
                    .until_n_ready(piece)
                    .await
                    .context("bandwidth quota capacity")?;
            }
            remaining -= u64::from(piece.get());
        }
        Ok(())
    }
}

/// The limit that actually constrains a transfer, and where it came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BindingLimit {
    pub bytes_per_second: u64,
    pub source: LimitSource,
}

#[derive(Debug, Default)]
struct RegistryState {
    /// Set by hand and independent of the schedule, so a profile switch never clears it.
    manual: Option<BandwidthLimiter>,
    global: Option<BandwidthLimiter>,
    scoped: HashMap<LimitScope, BandwidthLimiter>,
    /// The packages' own limits, independent of the schedule like `manual`.
    packages: HashMap<PackageId, BandwidthLimiter>,
    /// The hand-set upload limit, independent of the schedule like `manual`.
    upload_manual: BandwidthLimiter,
    /// The active profile's upload limit.
    upload_global: BandwidthLimiter,
}

/// The global limiter plus every configured scoped one.
#[derive(Clone, Debug, Default)]
pub struct LimiterRegistry {
    state: Arc<RwLock<RegistryState>>,
}

impl LimiterRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the whole limit set — the profile switch.
    ///
    /// Buckets that survive the switch are updated in place, so a transfer already waiting
    /// on one continues under the new quota instead of restarting its wait.
    pub fn apply(&self, global: Option<u64>, scoped: &[(LimitScope, u64)]) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|error| error.into_inner());
        match (&state.global, global) {
            (Some(limiter), rate) => limiter.set_limit(rate),
            (None, rate) => state.global = Some(BandwidthLimiter::new(rate)),
        }
        state
            .scoped
            .retain(|scope, _| scoped.iter().any(|(other, _)| other == scope));
        for (scope, rate) in scoped {
            match state.scoped.get(scope) {
                Some(limiter) => limiter.set_limit(Some(*rate)),
                None => {
                    state
                        .scoped
                        .insert(scope.clone(), BandwidthLimiter::new(Some(*rate)));
                }
            }
        }
    }

    /// Replaces the hand-set global limit, which survives every profile switch.
    pub fn set_manual_limit(&self, bytes_per_second: Option<u64>) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|error| error.into_inner());
        match &state.manual {
            Some(limiter) => limiter.set_limit(bytes_per_second),
            None => state.manual = Some(BandwidthLimiter::new(bytes_per_second)),
        }
    }

    /// Replaces the packages' own limits (RD-1100-01) — every package that has one.
    ///
    /// Updated in place like [`Self::apply`]: a package whose limit changes keeps its bucket, so
    /// its running transfers continue under the new quota; a package left out loses its limit.
    pub fn set_package_limits(&self, limits: &[(PackageId, u64)]) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|error| error.into_inner());
        state
            .packages
            .retain(|package, _| limits.iter().any(|(other, _)| other == package));
        for (package, rate) in limits {
            match state.packages.get(package) {
                Some(limiter) => limiter.set_limit(Some(*rate)),
                None => {
                    state
                        .packages
                        .insert(*package, BandwidthLimiter::new(Some(*rate)));
                }
            }
        }
    }

    /// Replaces the active profile's upload limit — the upload half of the profile switch.
    ///
    /// Updated in place like [`Self::apply`], so an upload already waiting continues under
    /// the new quota at its next slice instead of starting over.
    pub fn apply_upload(&self, bytes_per_second: Option<u64>) {
        self.state
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .upload_global
            .set_limit(bytes_per_second);
    }

    /// Replaces the hand-set upload limit, which survives every profile switch.
    pub fn set_manual_upload_limit(&self, bytes_per_second: Option<u64>) {
        self.state
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .upload_manual
            .set_limit(bytes_per_second);
    }

    /// The limiters an upload has to pass.
    fn upload_chain(&self) -> Vec<(LimitSource, BandwidthLimiter)> {
        let state = self.state.read().unwrap_or_else(|error| error.into_inner());
        vec![
            (LimitSource::Manual, state.upload_manual.clone()),
            (LimitSource::Global, state.upload_global.clone()),
        ]
    }

    /// The limiters a transfer has to pass, from the broadest to the narrowest.
    fn chain(&self, scope: &TransferScope) -> Vec<(LimitSource, BandwidthLimiter)> {
        let state = self.state.read().unwrap_or_else(|error| error.into_inner());
        let mut chain = Vec::new();
        if let Some(manual) = state.manual.clone() {
            chain.push((LimitSource::Manual, manual));
        }
        if let Some(global) = state.global.clone() {
            chain.push((LimitSource::Global, global));
        }
        for (source, key) in scope.keys() {
            if let Some(limiter) = state.scoped.get(&key) {
                chain.push((source, limiter.clone()));
            }
        }
        if let Some(limiter) = scope
            .package_id
            .and_then(|package| state.packages.get(&package))
        {
            chain.push((LimitSource::Package, limiter.clone()));
        }
        chain
    }

    /// Waits until every applicable bucket has released `bytes`.
    pub async fn acquire(&self, scope: &TransferScope, bytes: usize) -> Result<()> {
        acquire_all(self.chain(scope), bytes).await
    }

    /// The strictest limit applying to a scope, for the "why is this slow" display.
    #[must_use]
    pub fn binding_limit(&self, scope: &TransferScope) -> Option<BindingLimit> {
        strictest(self.chain(scope))
    }

    /// The strictest upload limit — hand-set or the active profile's — and where it comes from.
    #[must_use]
    pub fn upload_binding_limit(&self) -> Option<BindingLimit> {
        strictest(self.upload_chain())
    }

    /// A handle that already knows its scope, handed to the transports.
    #[must_use]
    pub fn scoped(&self, scope: TransferScope) -> ScopedLimiter {
        ScopedLimiter {
            registry: self.clone(),
            scope,
            direction: Direction::Download,
        }
    }

    /// The handle every upload holds: S3, rclone's rate and the storage plugins.
    #[must_use]
    pub fn upload(&self) -> ScopedLimiter {
        ScopedLimiter {
            registry: self.clone(),
            scope: TransferScope::default(),
            direction: Direction::Upload,
        }
    }
}

async fn acquire_all(chain: Vec<(LimitSource, BandwidthLimiter)>, bytes: usize) -> Result<()> {
    for (_, limiter) in chain {
        limiter.acquire(bytes).await?;
    }
    Ok(())
}

fn strictest(chain: Vec<(LimitSource, BandwidthLimiter)>) -> Option<BindingLimit> {
    chain
        .into_iter()
        .filter_map(|(source, limiter)| {
            limiter.limit().map(|bytes_per_second| BindingLimit {
                bytes_per_second,
                source,
            })
        })
        .min_by_key(|limit| limit.bytes_per_second)
}

/// Which chain a handle acquires from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Direction {
    Download,
    Upload,
}

/// A limiter bound to one transfer's scope; what the transports actually hold.
#[derive(Clone, Debug)]
pub struct ScopedLimiter {
    registry: LimiterRegistry,
    scope: TransferScope,
    direction: Direction,
}

impl ScopedLimiter {
    /// A limiter that never waits, for tests and for transports outside the queue.
    #[must_use]
    pub fn unlimited() -> Self {
        Self {
            registry: LimiterRegistry::new(),
            scope: TransferScope::default(),
            direction: Direction::Download,
        }
    }

    pub async fn acquire(&self, bytes: usize) -> Result<()> {
        match self.direction {
            Direction::Download => self.registry.acquire(&self.scope, bytes).await,
            Direction::Upload => acquire_all(self.registry.upload_chain(), bytes).await,
        }
    }

    #[must_use]
    pub fn binding_limit(&self) -> Option<BindingLimit> {
        match self.direction {
            Direction::Download => self.registry.binding_limit(&self.scope),
            Direction::Upload => self.registry.upload_binding_limit(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rd_core::DownloadKind;

    use super::{BandwidthLimiter, LimiterRegistry};
    use crate::scope::{LimitScope, LimitSource, TransferScope};

    #[test]
    fn quota_can_be_reconfigured_through_a_clone() {
        let limiter = BandwidthLimiter::new(None);
        let worker = limiter.clone();
        assert_eq!(worker.limit(), None);

        limiter.set_limit(Some(1024));
        assert_eq!(worker.limit(), Some(1024));

        worker.set_limit(Some(0));
        assert_eq!(limiter.limit(), None);
    }

    #[test]
    fn the_strictest_applicable_limit_is_reported_with_its_scope() {
        let registry = LimiterRegistry::new();
        let scope = TransferScope {
            kind: Some(DownloadKind::Http),
            host: Some("example.com".to_owned()),
            ..TransferScope::default()
        };
        registry.apply(
            Some(1_000_000),
            &[
                (LimitScope::Protocol(DownloadKind::Http), 500_000),
                (LimitScope::Host("example.com".to_owned()), 250_000),
            ],
        );
        let binding = registry.binding_limit(&scope).expect("a limit applies");
        assert_eq!(binding.bytes_per_second, 250_000);
        assert_eq!(binding.source, LimitSource::Host);

        // A scope the narrow bucket does not cover falls back to the next strictest.
        let other = TransferScope {
            kind: Some(DownloadKind::Http),
            host: Some("other.example".to_owned()),
            ..TransferScope::default()
        };
        let binding = registry.binding_limit(&other).expect("a limit applies");
        assert_eq!(binding.bytes_per_second, 500_000);
        assert_eq!(binding.source, LimitSource::Protocol);
    }

    #[test]
    fn a_switch_removes_buckets_the_new_profile_does_not_define() {
        let registry = LimiterRegistry::new();
        let scope = TransferScope {
            kind: Some(DownloadKind::Usenet),
            ..TransferScope::default()
        };
        registry.apply(
            None,
            &[(LimitScope::Protocol(DownloadKind::Usenet), 100_000)],
        );
        assert!(registry.binding_limit(&scope).is_some());
        registry.apply(None, &[]);
        assert!(registry.binding_limit(&scope).is_none());
    }

    #[tokio::test]
    async fn an_unlimited_registry_never_waits() {
        let registry = LimiterRegistry::new();
        registry.apply(None, &[]);
        registry
            .scoped(TransferScope::default())
            .acquire(8 * 1024 * 1024)
            .await
            .expect("no wait");
    }
}

#[cfg(test)]
mod manual_tests {
    use super::LimiterRegistry;
    use crate::scope::{LimitSource, TransferScope};

    #[test]
    fn the_hand_set_limit_survives_a_profile_switch_and_can_be_the_binding_one() {
        let registry = LimiterRegistry::new();
        let scope = TransferScope::default();
        registry.set_manual_limit(Some(100_000));
        registry.apply(Some(400_000), &[]);
        let binding = registry.binding_limit(&scope).expect("a limit applies");
        assert_eq!(binding.source, LimitSource::Manual);
        assert_eq!(binding.bytes_per_second, 100_000);

        // Switching to a stricter profile makes the profile the binding one; the manual
        // limit is still there.
        registry.apply(Some(50_000), &[]);
        let binding = registry.binding_limit(&scope).expect("a limit applies");
        assert_eq!(binding.source, LimitSource::Global);
        registry.apply(None, &[]);
        assert_eq!(
            registry.binding_limit(&scope).map(|limit| limit.source),
            Some(LimitSource::Manual)
        );
    }
}

#[cfg(test)]
#[path = "upload_tests.rs"]
mod upload_tests;

#[cfg(test)]
#[path = "package_tests.rs"]
mod package_tests;

#[cfg(test)]
#[path = "fairness_tests.rs"]
mod fairness_tests;
