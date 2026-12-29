//! A multihoster account's limit for one hoster (RD-1540-01), and the one form of a hoster's
//! name the account choice keys on (RD-1540-03).
//!
//! A multihoster serves links of many hosters and keeps a quota per hoster: Real-Debrid's
//! `realdebrid.limit_reached`, AllDebrid's `alldebrid.temporarily_unavailable`, LinkSnappy's
//! `linksnappy.host_unavailable`. Such a failure says nothing about the account's other hosters
//! and nothing about another account that covers the same one, so the scheduler holds exactly
//! the pair (account, hoster) and starts the file on the next account. `…host_unsupported` is
//! the same with no wait the hoster announces: the account does not serve that hoster (any more).

use crate::{Failure, FailureKind};

/// The ends of the stable codes that report a limit or a refusal for one hoster only.
pub const HOST_HOLD_SUFFIXES: [&str; 5] = [
    ".limit_reached",
    ".host_unavailable",
    ".temporarily_unavailable",
    HOST_UNSUPPORTED_SUFFIX,
    LOGIN_THROTTLED_SUFFIX,
];

/// The end of the code that says the account does not serve the hoster at all.
pub const HOST_UNSUPPORTED_SUFFIX: &str = ".host_unsupported";

/// The end of the code that says the hoster takes no further sign-ins of the account for now
/// (RD-1730-01). Every file that tried on its own would set the limit off again.
const LOGIN_THROTTLED_SUFFIX: &str = ".login_throttled";

/// How long a pair is held when the failure names no wait: a quota of a day or an hour comes
/// back within it, and a hoster the account dropped is asked again with its next catalogue.
pub const DEFAULT_HOST_HOLD_SECONDS: u64 = 60 * 60;

/// How long a pair is held after a transient refusal that names no wait of its own.
const DEFAULT_TRANSIENT_HOLD_SECONDS: u64 = 5 * 60;

/// Whether `failure` holds only the pair of the account it ran through and the link's hoster.
#[must_use]
pub fn is_host_hold(failure: &Failure) -> bool {
    failure.code.as_deref().is_some_and(|code| {
        HOST_HOLD_SUFFIXES
            .iter()
            .any(|suffix| code.ends_with(suffix))
    })
}

/// Whether `failure` says the account does not serve the link's hoster.
#[must_use]
pub fn is_host_unsupported(failure: &Failure) -> bool {
    failure
        .code
        .as_deref()
        .is_some_and(|code| code.ends_with(HOST_UNSUPPORTED_SUFFIX))
}

/// Whether `failure` says the hoster takes no further sign-ins of the account for now.
#[must_use]
pub fn is_login_throttled(failure: &Failure) -> bool {
    failure
        .code
        .as_deref()
        .is_some_and(|code| code.ends_with(LOGIN_THROTTLED_SUFFIX))
}

/// Seconds the pair stays held: the wait the failure names, else a default of its class.
#[must_use]
pub fn host_hold_seconds(failure: &Failure) -> u64 {
    match failure.category {
        FailureKind::RateLimited {
            retry_after_seconds,
        }
        | FailureKind::IpBlocked {
            retry_after_seconds,
        } => retry_after_seconds.unwrap_or(DEFAULT_HOST_HOLD_SECONDS),
        FailureKind::Transient {
            retry_after_seconds,
        } => retry_after_seconds.unwrap_or(DEFAULT_TRANSIENT_HOLD_SECONDS),
        _ => DEFAULT_HOST_HOLD_SECONDS,
    }
    .max(1)
}

/// The form of a hoster's name a hold and a per-host order key on: [`crate::host_key`], with
/// a hoster's alias (`rg.to`) turned into the name its provider lists it under
/// (`rapidgator.net`).
#[must_use]
pub fn canonical_host(host: &str) -> String {
    canonical_host_with(host, &rd_provider_registry::host_aliases())
}

/// [`canonical_host`] against an alias table of `(alias, canonical)` pairs.
#[must_use]
pub fn canonical_host_with(host: &str, aliases: &[(String, String)]) -> String {
    let host = crate::host_key(host);
    aliases
        .iter()
        .find(|(alias, _)| crate::host_key(alias) == host)
        .map_or(host, |(_, canonical)| crate::host_key(canonical))
}

/// The slug of the hoster a link belongs to, when a hoster provider claims it: the provider
/// whose own account comes before every multihoster.
#[must_use]
pub fn hoster_slug(url: &url::Url) -> Option<String> {
    rd_provider_registry::provider_for_url(url).map(|spec| spec.slug)
}

/// The slug of `provider` as its plugin writes it, when that provider fetches other hosters'
/// links for an account; `None` for a hoster and for a provider no plugin declares.
#[must_use]
pub fn multihoster_slug(provider: &str) -> Option<String> {
    rd_provider_registry::by_slug(provider)
        .filter(|spec| spec.kind == rd_provider_registry::ProviderKind::Multihoster)
        .map(|spec| spec.slug)
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_HOST_HOLD_SECONDS, canonical_host_with, host_hold_seconds, is_host_hold,
        is_host_unsupported,
    };
    use crate::{Failure, FailureKind};

    fn coded(category: FailureKind, code: &str) -> Failure {
        Failure::coded(category, code, "limit")
    }

    #[test]
    fn the_multihosters_hoster_codes_hold_a_pair_and_nothing_else_does() {
        let limited = FailureKind::RateLimited {
            retry_after_seconds: Some(3600),
        };
        let transient = FailureKind::Transient {
            retry_after_seconds: Some(300),
        };
        for code in [
            "realdebrid.limit_reached",
            "debridlink.limit_reached",
            "torbox.limit_reached",
            "linksnappy.limit_reached",
            "linksnappy.host_unavailable",
        ] {
            assert!(is_host_hold(&coded(limited.clone(), code)), "{code}");
        }
        assert!(is_host_hold(&coded(
            transient.clone(),
            "alldebrid.temporarily_unavailable"
        )));
        assert!(is_host_hold(&coded(
            FailureKind::Unsupported,
            "realdebrid.host_unsupported"
        )));
        assert!(!is_host_hold(&coded(
            limited.clone(),
            "ddownload.traffic_exhausted"
        )));
        assert!(!is_host_hold(&coded(transient, "download.range_ignored")));
        assert!(!is_host_hold(&Failure::new(limited, "uncoded")));
    }

    #[test]
    fn only_host_unsupported_says_the_account_does_not_serve_the_hoster() {
        assert!(is_host_unsupported(&coded(
            FailureKind::Unsupported,
            "alldebrid.host_unsupported"
        )));
        assert!(!is_host_unsupported(&coded(
            FailureKind::RateLimited {
                retry_after_seconds: None
            },
            "alldebrid.limit_reached"
        )));
    }

    #[test]
    fn a_hold_lasts_the_announced_wait_or_a_default_of_its_class() {
        assert_eq!(
            host_hold_seconds(&coded(
                FailureKind::RateLimited {
                    retry_after_seconds: Some(1800)
                },
                "realdebrid.limit_reached"
            )),
            1800
        );
        assert_eq!(
            host_hold_seconds(&coded(
                FailureKind::RateLimited {
                    retry_after_seconds: None
                },
                "realdebrid.limit_reached"
            )),
            DEFAULT_HOST_HOLD_SECONDS
        );
        assert_eq!(
            host_hold_seconds(&coded(
                FailureKind::Transient {
                    retry_after_seconds: None
                },
                "alldebrid.temporarily_unavailable"
            )),
            300
        );
        assert_eq!(
            host_hold_seconds(&coded(
                FailureKind::Unsupported,
                "realdebrid.host_unsupported"
            )),
            DEFAULT_HOST_HOLD_SECONDS
        );
    }

    #[test]
    fn an_alias_becomes_the_hosters_listed_name() {
        let aliases = vec![("rg.to".to_owned(), "rapidgator.net".to_owned())];
        assert_eq!(canonical_host_with("RG.to", &aliases), "rapidgator.net");
        assert_eq!(
            canonical_host_with("www.rapidgator.net", &aliases),
            "rapidgator.net"
        );
        assert_eq!(
            canonical_host_with("nitroflare.com", &aliases),
            "nitroflare.com"
        );
    }
}
