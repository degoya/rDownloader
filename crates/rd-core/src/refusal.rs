//! Which failures are a hoster refusing a request of ours (RD-1730-10).

use crate::{Failure, FailureKind, is_account_traffic_exhausted};

/// The code of a request the hoster answered with an HTTP error status, whoever sent it.
const ANSWERED_CODE: &str = "download.http_status";

/// Codes of a plugin's request that got no answer at all: no connection, a broken one, or silence
/// until the time limit.
const UNANSWERED_CODES: [&str; 2] = ["plugin.http_error", "plugin.http_timeout"];

/// Whether `code` says that a plugin's request got no answer. That says nothing about the hoster:
/// the line, a VPN or a proxy of this side may be down.
#[must_use]
pub fn is_unanswered(code: &str) -> bool {
    UNANSWERED_CODES.contains(&code)
}

/// Whether `failure` is `hoster` (a provider slug) answering a request with a refusal.
///
/// A request without an answer is none (RD-1740-06), nor is a connection that broke while the file
/// was coming in (`download.network_failed`), nor anything that went wrong on this machine. Nor is a used-up allowance: the hoster answered,
/// and the account is not asked again before the wait ends.
#[must_use]
pub fn refused_by_hoster(hoster: &str, failure: &Failure) -> bool {
    let Some(code) = failure.code.as_deref() else {
        return false;
    };
    !is_used_up(failure)
        && (code == ANSWERED_CODE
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
            "strict.http_error",
            "download.http_status",
        ] {
            assert!(refused_by_hoster("strict", &transient(code)), "{code}");
        }
        for code in [
            "plugin.http_error",
            "plugin.http_timeout",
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
