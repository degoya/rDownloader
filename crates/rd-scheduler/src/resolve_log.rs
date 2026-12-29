//! A resolver's failure in the log (RD-1600-09).
//!
//! A failure a resolver reports was stored on the download and nowhere else: the `warn` of a
//! failed attempt covers an `Err` of the attempt, not the failure a plugin answers with. So the
//! diagnostic bundle held not one line about ten ddownload files that failed with
//! `ddownload.http_error`, nor which status the hoster gave or at which step. Now each one is a
//! `warn` with the failure's code, its kind, and the `status` and `step` parameters when the
//! plugin set them. No other parameter goes out: a page diagnosis or a message may name a file.

use rd_core::{DownloadFile, Failure, FailureKind};

/// The parameters of a failure that may be logged: numbers and fixed words a plugin chose.
const LOGGED_PARAMS: [&str; 2] = ["status", "step"];

/// Logs `failure`, the answer of the resolvers for `file`.
pub(crate) fn resolve_failed(file: &DownloadFile, failure: &Failure) {
    let param = |name: &str| {
        LOGGED_PARAMS
            .contains(&name)
            .then(|| failure.params.get(name).cloned())
            .flatten()
    };
    tracing::warn!(
        code = failure.code.as_deref().unwrap_or("resolver.failed"),
        kind = kind_name(&failure.category),
        status = param("status"),
        step = param("step"),
        download_id = %file.id,
        "the link could not be resolved"
    );
}

/// Logs that `file` has had its last try and why it failed, after `tries` of them: the code of the last failure alone,
/// because its text may name a file or an address (RD-1740-06).
pub(crate) fn failed_after_last_try(file: &DownloadFile, failure: &Failure, tries: u32) {
    tracing::warn!(
        reason = failure.code.as_deref().unwrap_or("unknown"),
        kind = kind_name(&failure.category),
        tries,
        download_id = %file.id,
        "the download failed after its last try"
    );
}

/// `kind`'s name as the REST answer spells it.
pub(crate) const fn kind_name(kind: &FailureKind) -> &'static str {
    match kind {
        FailureKind::Transient { .. } => "transient",
        FailureKind::Permanent => "permanent",
        FailureKind::Offline => "offline",
        FailureKind::AuthRequired => "auth_required",
        FailureKind::AccountInvalid => "account_invalid",
        FailureKind::RateLimited { .. } => "rate_limited",
        FailureKind::NeedsCaptcha => "needs_captcha",
        FailureKind::Unsupported => "unsupported",
        FailureKind::IpBlocked { .. } => "ip_blocked",
        FailureKind::CaptchaFailed => "captcha_failed",
    }
}

#[cfg(test)]
mod tests {
    use rd_core::{Failure, FailureKind};

    use super::kind_name;

    #[test]
    fn a_kind_is_named_as_the_rest_answer_spells_it() {
        for kind in [
            FailureKind::Transient {
                retry_after_seconds: Some(3),
            },
            FailureKind::Permanent,
            FailureKind::Offline,
            FailureKind::AuthRequired,
            FailureKind::AccountInvalid,
            FailureKind::RateLimited {
                retry_after_seconds: None,
            },
            FailureKind::NeedsCaptcha,
            FailureKind::Unsupported,
            FailureKind::IpBlocked {
                retry_after_seconds: None,
            },
            FailureKind::CaptchaFailed,
        ] {
            let tagged = serde_json::to_value(Failure::new(kind.clone(), "x")).expect("json");
            assert_eq!(tagged["category"]["kind"], kind_name(&kind), "{kind:?}");
        }
    }
}
