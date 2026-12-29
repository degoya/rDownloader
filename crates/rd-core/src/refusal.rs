//! Which failures are a hoster refusing a request of ours (RD-1730-10).

use crate::{Failure, FailureKind, is_account_traffic_exhausted};

/// Codes of a request the hoster did not answer as asked, whoever sent it: an HTTP error status,
/// and a request of the hoster's plugin that failed or got no answer in time.
const REQUEST_CODES: [&str; 3] = [
    "download.http_status",
    "plugin.http_error",
    "plugin.http_timeout",
];

/// Whether `failure` is a request `hoster` (a provider slug) refused or failed to answer.
///
/// A connection that broke while the file was coming in is none (`download.network_failed`), nor
/// is anything that went wrong on this machine. Nor is a used-up allowance: the hoster answered,
/// and the account is not asked again before the wait ends.
#[must_use]
pub fn refused_by_hoster(hoster: &str, failure: &Failure) -> bool {
    let Some(code) = failure.code.as_deref() else {
        return false;
    };
    !is_used_up(failure)
        && (REQUEST_CODES.contains(&code)
            || code
                .strip_prefix(hoster)
                .is_some_and(|rest| rest.starts_with('.')))
}

/// Whether the account's allowance at the hoster is used up, in either of the two ways a plugin
/// says it: `….traffic_exhausted` holds the account and checks it in between, `….limit_reached`
/// holds it for this hoster until the wait ends.
fn is_used_up(failure: &Failure) -> bool {
    is_account_traffic_exhausted(failure)
        || (matches!(failure.category, FailureKind::RateLimited { .. })
            && failure
                .code
                .as_deref()
                .is_some_and(|code| code.ends_with(".limit_reached")))
}

#[cfg(test)]
mod tests {
    use super::refused_by_hoster;
    use crate::{Failure, FailureKind};

    fn transient(code: &str) -> Failure {
        Failure::coded(
            FailureKind::Transient {
                retry_after_seconds: None,
            },
            code,
            "no",
        )
    }

    #[test]
    fn only_the_hosters_own_refusals_count() {
        for code in [
            "strict.server_error",
            "download.http_status",
            "plugin.http_timeout",
        ] {
            assert!(refused_by_hoster("strict", &transient(code)), "{code}");
        }
        for code in [
            "download.network_failed",
            "download.local_io",
            "strictly.server_error",
            "other.server_error",
        ] {
            assert!(!refused_by_hoster("strict", &transient(code)), "{code}");
        }
        assert!(!refused_by_hoster(
            "strict",
            &Failure::new(FailureKind::Permanent, "without a code")
        ));
    }

    #[test]
    fn used_up_traffic_is_a_wait_and_no_refusal() {
        let limited = |code: &str| {
            Failure::coded(
                FailureKind::RateLimited {
                    retry_after_seconds: Some(7_200),
                },
                code,
                "wait",
            )
        };
        for code in ["strict.traffic_exhausted", "strict.limit_reached"] {
            assert!(!refused_by_hoster("strict", &limited(code)), "{code}");
        }
        assert!(refused_by_hoster("strict", &limited("strict.rate_limited")));
    }
}
