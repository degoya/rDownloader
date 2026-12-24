//! MediaFire's protocol logic, written once for both builds.
//!
//! Every function here takes the host as a parameter rather than reaching for one, so the same
//! code runs against the native `ResolverHost` and against the WIT imports. The two adapters
//! that supply it — `native.rs` and `guest.rs` — hold nothing but type conversions.
//!
//! The route is the one the job file decided: the API for everything the API answers without
//! a session token (name, size, SHA-256, privacy, password state, link checks in batches),
//! the file page only for the direct link. There is no account: `credentials = "none"`, so
//! `check_account` is refused and `resolve` ignores whatever account the request names.

pub(crate) mod api;
mod flow;

use std::collections::HashMap;

use mediafire_common::{
    address::{self, Address},
    api::FileInfo,
};
use plugin_common::address::Parts;
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, LinkCheck, PluginHost, ResolveInput, Resolved,
};

use self::api::coded;
use crate::messages;

/// Whether this plugin claims `url`: a file address, or a bare key that may be one.
#[must_use]
pub(crate) fn matches(url: &str) -> bool {
    matches!(
        address::parse(url),
        Some(Address::File { .. } | Address::Bare { .. })
    )
}

/// Hoster domains this plugin serves. A single hoster serves its own, so neither the host nor
/// the account changes the answer — the arguments are here because a multihoster's catalogue
/// does depend on both.
pub(crate) async fn hosters<H: PluginHost>(
    _host: &H,
    _account_id: &str,
) -> Result<Vec<String>, Failure> {
    Ok(plugin_common::own_hosters(crate::HOSTERS))
}

/// There is no account to check: public files need none, and the premium route is not
/// offered (see `lib.rs`).
pub(crate) async fn check_account<H: PluginHost>(
    _host: &H,
    _account_id: &str,
) -> Result<Account, Failure> {
    Err(coded(FailureKind::Unsupported, messages::NO_ACCOUNT))
}

/// Turns a file link into a download: the API for what the file is, the page for where it is.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let (key, bare) = file_key(&request.url)?;
    let info = match api::file_info(host, &key).await {
        Ok(info) => info,
        // The API reports an unknown *file* key as "missing" (111), a folder key included.
        // A bare key is asked about as a folder before that is called an invalid link.
        Err(failure)
            if bare
                && failure.code.as_deref() == Some(messages::INVALID_LINK.0)
                && api::is_folder(host, &key).await =>
        {
            return Err(coded(FailureKind::Unsupported, messages::FOLDER_NOT_FILE));
        }
        Err(failure) => return Err(failure),
    };
    if info.private {
        return Err(coded(FailureKind::Permanent, messages::PRIVATE_FILE));
    }
    if info.password_protected {
        return Err(coded(FailureKind::Permanent, messages::PASSWORD_REQUIRED));
    }
    if !info.ready {
        return Err(coded(
            FailureKind::Transient(Some(300)),
            messages::FILE_NOT_READY,
        ));
    }
    let url = flow::direct_link(host, &key).await?;
    Parts::require(&url).map_err(|error| api::invalid_url(&error))?;
    Ok(Resolved {
        file_name: Some(info.name)
            .filter(|name| !name.is_empty())
            .or_else(|| last_segment(&url)),
        size: info.size,
        checksum: info.hash.map(|hash| ("sha256".to_owned(), hash)),
        url,
        headers: Vec::new(),
    })
}

/// Most keys one check asks about by themselves after a refused batch: as many links as the host
/// hands over in one call.
const SINGLE_CHECKS: usize = 25;

/// What the API said about one file.
enum Verdict {
    Found(FileInfo),
    Gone,
}

/// Batched link check through `file/get_info`, up to [`api::CHECK_BATCH`] keys per call.
///
/// Offline is only a key the API names as unknown: listed as `skipped`, or refused with 110 when
/// it was asked about alone. Every other answer leaves its links unknown (RD-1650-15): an error,
/// a page, a key the answer does not mention. After a rate limit nothing more is asked.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    let keyed: Vec<(&String, Option<String>)> = request
        .urls
        .iter()
        .map(|url| (url, file_key(url).ok().map(|(key, _)| key)))
        .collect();
    let keys: Vec<&str> = keyed.iter().filter_map(|(_, key)| key.as_deref()).collect();
    let mut verdicts = HashMap::new();
    for chunk in keys.chunks(api::CHECK_BATCH) {
        let asked = match ask(host, chunk, &mut verdicts).await {
            // The refusal of several keys at once does not say which of them it means.
            Err(failure) if is_unknown_key(&failure) => {
                ask_one_by_one(host, chunk, &mut verdicts).await
            }
            answered => answered,
        };
        if asked.is_err_and(|failure| matches!(failure.kind, FailureKind::RateLimited(_))) {
            break;
        }
    }
    Ok(keyed
        .iter()
        .map(
            |(url, key)| match key.as_deref().and_then(|key| verdicts.get(key)) {
                Some(Verdict::Found(info)) => LinkCheck::online(
                    url,
                    Some(info.name.clone()).filter(|name| !name.is_empty()),
                    info.size,
                ),
                Some(Verdict::Gone) => LinkCheck::offline(url),
                None => LinkCheck::unknown(url),
            },
        )
        .collect())
}

/// Asks about `keys` in one call and notes what the answer says about each. One key refused with
/// 110 is noted as gone; for several that refusal is handed back.
async fn ask<'a, H: PluginHost>(
    host: &H,
    keys: &[&'a str],
    verdicts: &mut HashMap<&'a str, Verdict>,
) -> Result<(), Failure> {
    let answer = match api::file_infos(host, keys).await {
        Ok(answer) => answer,
        Err(failure) => {
            return match keys {
                [key] if is_unknown_key(&failure) => {
                    verdicts.insert(*key, Verdict::Gone);
                    Ok(())
                }
                _ => Err(failure),
            };
        }
    };
    for &key in keys {
        if let Some(info) = answer.files.iter().find(|info| info.key == key) {
            verdicts.insert(key, Verdict::Found(info.clone()));
        } else if answer.skipped.iter().any(|skipped| skipped == key) {
            verdicts.insert(key, Verdict::Gone);
        }
    }
    Ok(())
}

/// Asks about the first [`SINGLE_CHECKS`] of `keys` one call each, until a rate limit, which is
/// handed back.
async fn ask_one_by_one<'a, H: PluginHost>(
    host: &H,
    keys: &[&'a str],
    verdicts: &mut HashMap<&'a str, Verdict>,
) -> Result<(), Failure> {
    for key in keys.iter().take(SINGLE_CHECKS) {
        match ask(host, std::slice::from_ref(key), verdicts).await {
            Err(failure) if matches!(failure.kind, FailureKind::RateLimited(_)) => {
                return Err(failure);
            }
            // Any other failure leaves this one key unknown.
            _ => {}
        }
    }
    Ok(())
}

/// Error 110: the API does not know the key.
fn is_unknown_key(failure: &Failure) -> bool {
    failure.code.as_deref() == Some(messages::FILE_UNAVAILABLE.0)
}

/// The file key of a link, and whether the link left open that it might be a folder.
fn file_key(url: &str) -> Result<(String, bool), Failure> {
    match address::parse(url) {
        Some(Address::File { key }) => Ok((key, false)),
        Some(Address::Bare { key }) => Ok((key, true)),
        Some(Address::Folder { .. } | Address::Keys(_)) => {
            Err(coded(FailureKind::Unsupported, messages::FOLDER_NOT_FILE))
        }
        None if Parts::of(url).is_none() => {
            Err(coded(FailureKind::Permanent, messages::INVALID_LINK))
        }
        None => Err(coded(FailureKind::Unsupported, messages::UNSUPPORTED_LINK)),
    }
}

fn last_segment(url: &str) -> Option<String> {
    Parts::of(url)?.last_segment().map(str::to_owned)
}
