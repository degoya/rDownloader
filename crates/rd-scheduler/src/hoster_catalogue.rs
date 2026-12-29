//! Per-account hoster catalogues served by the account's resolver, cached for an hour.
//!
//! Here rather than in the HTTP layer since RD-1540-01: the dispatch pass picks a file's account
//! at its start from the accounts that cover its hoster, and the LinkGrabber's online check picks
//! from the same catalogues. One cache for both, so the two never disagree about who covers what.

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use rd_core::AccountId;
use rd_plugin_host::ResolverService;
use url::Url;

/// How long a catalogue is served from the cache before the resolver is asked again.
pub const CACHE_TTL: Duration = Duration::from_secs(60 * 60);
/// How long a catalogue the resolver could not deliver is not asked for again.
///
/// Without it every link of an enqueue asked the resolver once more for a catalogue it had just
/// failed to deliver: 500 links, 500 failing calls, each with its own timeout.
const FAILURE_TTL: Duration = Duration::from_secs(5 * 60);

struct Entry {
    fetched_at: Instant,
    hosters: Vec<String>,
}

static CATALOGUES: OnceLock<Mutex<HashMap<AccountId, Entry>>> = OnceLock::new();
static FAILURES: OnceLock<Mutex<HashMap<AccountId, Instant>>> = OnceLock::new();
/// The accounts whose catalogue a background fetch is asking for right now.
static FETCHING: OnceLock<Mutex<HashSet<AccountId>>> = OnceLock::new();

fn failed_recently(account_id: AccountId) -> bool {
    FAILURES
        .get()
        .and_then(|lock| lock.lock().ok())
        .and_then(|guard| guard.get(&account_id).copied())
        .is_some_and(|failed_at| failed_at.elapsed() < FAILURE_TTL)
}

fn remember_failure(account_id: AccountId, failed: bool) {
    let lock = FAILURES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = lock.lock() {
        if failed {
            guard.insert(account_id, Instant::now());
        } else {
            guard.remove(&account_id);
        }
    }
}

fn cached(account_id: AccountId, allow_stale: bool) -> Option<Vec<String>> {
    let lock = CATALOGUES.get_or_init(|| Mutex::new(HashMap::new()));
    let guard = lock.lock().ok()?;
    let entry = guard.get(&account_id)?;
    (allow_stale || entry.fetched_at.elapsed() < CACHE_TTL).then(|| entry.hosters.clone())
}

pub(crate) fn remember(account_id: AccountId, hosters: &[String]) {
    let lock = CATALOGUES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = lock.lock() {
        guard.insert(
            account_id,
            Entry {
                fetched_at: Instant::now(),
                hosters: hosters.to_vec(),
            },
        );
    }
}

/// Drops the cached catalogue of an account (after edits or deletion), and a remembered
/// failure with it, so the next lookup asks the resolver again.
pub fn forget(account_id: AccountId) {
    if let Some(mut guard) = CATALOGUES.get().and_then(|lock| lock.lock().ok()) {
        guard.remove(&account_id);
    }
    remember_failure(account_id, false);
}

/// Strikes `host` from the account's cached catalogue: the account answered that it does not
/// serve it (`…host_unsupported`, RD-1540-01). The next fetch of the catalogue decides anew.
pub(crate) fn strike(account_id: AccountId, host: &str) {
    let Some(mut guard) = CATALOGUES.get().and_then(|lock| lock.lock().ok()) else {
        return;
    };
    if let Some(entry) = guard.get_mut(&account_id) {
        entry
            .hosters
            .retain(|hoster| rd_core::canonical_host(hoster) != host);
    }
}

/// Hoster domains the account can download from, cached for an hour per account.
/// Resolver failures log a warning and fall back to the last known list (or nothing); the
/// resolver is then left alone for [`FAILURE_TTL`].
pub async fn catalogue(resolvers: &ResolverService, account_id: AccountId) -> Vec<String> {
    if let Some(hosters) = cached(account_id, false) {
        return hosters;
    }
    if failed_recently(account_id) {
        return cached(account_id, true).unwrap_or_default();
    }
    match resolvers.hosters(account_id).await {
        Ok(hosters) => {
            remember(account_id, &hosters);
            remember_failure(account_id, false);
            hosters
        }
        Err(error) => {
            tracing::warn!(%account_id, error = %error.message, "hoster catalogue unavailable");
            remember_failure(account_id, true);
            cached(account_id, true).unwrap_or_default()
        }
    }
}

/// The catalogue as the cache holds it, however old, without asking the resolver; `None` when
/// it was never fetched. For the dispatch pass, which must not wait for a hoster's answer.
pub(crate) fn cached_catalogue(account_id: AccountId) -> Option<Vec<String>> {
    cached(account_id, true)
}

/// Whether the cached catalogue of `account_id` is missing or older than [`CACHE_TTL`], and no
/// recent failure says to leave the resolver alone.
pub(crate) fn wants_fetch(account_id: AccountId) -> bool {
    cached(account_id, false).is_none() && !failed_recently(account_id)
}

/// Marks a background fetch of `account_id` as running; `false` when one already is.
pub(crate) fn begin_fetch(account_id: AccountId) -> bool {
    FETCHING
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .is_ok_and(|mut fetching| fetching.insert(account_id))
}

/// Ends what [`begin_fetch`] began.
pub(crate) fn end_fetch(account_id: AccountId) {
    if let Some(mut fetching) = FETCHING.get().and_then(|lock| lock.lock().ok()) {
        fetching.remove(&account_id);
    }
}

/// Whether `url` points at one of the catalogue's hosters (or a subdomain of one).
#[must_use]
pub fn supports(hosters: &[String], url: &Url) -> bool {
    entry_for(hosters, url).is_some()
}

/// The entry of `hosters` that `url` belongs to: the name the catalogue uses, not the host.
#[must_use]
pub(crate) fn entry_for<'a>(hosters: &'a [String], url: &Url) -> Option<&'a str> {
    // The shared host form (audit 1.9.1, INTAKE-11), so a catalogue match and a host block
    // agree on what the link's host is.
    let host = rd_core::host_key(url.host_str()?);
    hosters
        .iter()
        .find(|hoster| {
            let hoster = hoster.to_ascii_lowercase();
            host == hoster || host.ends_with(&format!(".{hoster}"))
        })
        .map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::{
        cached_catalogue, failed_recently, forget, remember, remember_failure, strike, supports,
    };

    /// Engine audit 1.8, finding 8: a failed catalogue is remembered, so the next link does
    /// not ask the resolver again; editing the account forgets it.
    #[test]
    fn a_failed_catalogue_is_not_asked_for_again_until_it_is_forgotten() {
        let account = rd_core::AccountId::new();
        assert!(!failed_recently(account));
        remember_failure(account, true);
        assert!(failed_recently(account));
        forget(account);
        assert!(!failed_recently(account));
        remember_failure(account, true);
        remember_failure(account, false);
        assert!(!failed_recently(account), "a success clears it");
    }

    #[test]
    fn matches_hoster_and_subdomains_case_insensitively() {
        let hosters = vec!["rapidgator.net".to_owned(), "ddownload.com".to_owned()];
        let url = |value: &str| value.parse().expect("URL");
        assert!(supports(
            &hosters,
            &url("https://www.RapidGator.net/file/abc")
        ));
        assert!(supports(&hosters, &url("https://cdn7.ddownload.com/x")));
        assert!(!supports(&hosters, &url("https://notrapidgator.net/file")));
        assert!(!supports(&hosters, &url("https://example.com/file")));
    }

    /// RD-1540-01: a hoster the account says it does not serve leaves its cached catalogue.
    #[test]
    fn a_struck_hoster_leaves_the_cached_catalogue() {
        let account = rd_core::AccountId::new();
        remember(
            account,
            &["rapidgator.net".to_owned(), "nitroflare.com".to_owned()],
        );
        strike(account, "rapidgator.net");
        assert_eq!(
            cached_catalogue(account),
            Some(vec!["nitroflare.com".to_owned()])
        );
    }
}
