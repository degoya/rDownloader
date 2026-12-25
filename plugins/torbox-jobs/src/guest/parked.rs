//! Where a job is that is known by its digest alone: started, parked or gone (RD-1660-05).

use super::{
    Failure, FailureKind, Kind, RemoteHandle, RequestQuery, api, call, handle_for, messages,
    parked_handle, refuse, source,
};

/// Where TorBox holds a job.
pub(super) enum Whereabouts {
    /// In the kind's list, under this identifier.
    Started(String),
    /// In the queue, under this one.
    Queued(String),
    /// In the kind's list, given up by TorBox, and no other job of this content anywhere.
    Ended(String),
    Nowhere,
}

/// Looks for a job in the kind's list, then in the queue, then in the list again.
///
/// The third look is for a job TorBox starts between the first two: it is in neither answer,
/// and calling it gone would end a job that has just begun, or submit it a second time. The
/// usual cases cost one request (started) or two (parked).
///
/// A job that ended does not end the look: it can be an older one of the same content, and the
/// one that is looked for can be parked beside it (RD-1670-02).
pub(super) fn locate(
    kind: Kind,
    digest: &str,
    queued_id: Option<&str>,
    limit: u32,
) -> Result<Whereabouts, Failure> {
    if let Some(job) = listed(kind, digest, limit)?.filter(|job| !job.ended) {
        return Ok(Whereabouts::Started(job.id));
    }
    if let Some(id) = queued(kind, digest, queued_id)? {
        return Ok(Whereabouts::Queued(id));
    }
    Ok(match listed(kind, digest, limit)? {
        Some(job) if job.ended => Whereabouts::Ended(job.id),
        Some(job) => Whereabouts::Started(job.id),
        None => Whereabouts::Nowhere,
    })
}

/// The job the account holds for this content key and that can be followed, if any.
///
/// One that ended is none: following it would end the new row at once, with the reason of an
/// older attempt (RD-1670-02).
pub(super) fn held(
    account_id: &str,
    content_key: &str,
    limit: u32,
) -> Result<Option<RemoteHandle>, Failure> {
    // The key came back out of the host's own row, or was derived just now. It is checked
    // rather than trusted, because what is read out of it decides which endpoint is reached.
    let Some((kind, digest)) = source::split_key(content_key) else {
        return Err(refuse(messages::NOT_A_JOB, FailureKind::Unsupported));
    };
    // A lost submit may just as well have been parked, and a parked job is ours too.
    Ok(match locate(kind, digest, None, limit)? {
        Whereabouts::Started(id) => Some(handle_for(account_id, kind, id)),
        Whereabouts::Queued(id) => {
            api::Parked::new(content_key, None).map(|parked| parked_handle(account_id, id, &parked))
        }
        Whereabouts::Ended(_) | Whereabouts::Nowhere => None,
    })
}

/// The refusal's word, when it is one of TorBox's.
fn api_code(failure: &Failure) -> Option<&str> {
    failure
        .params
        .iter()
        .find(|(name, _)| name == "api_code")
        .map(|(_, value)| value.as_str())
}

/// Whether a refused create call may mean that the account holds the content already.
pub(super) fn may_be_held(refusal: &Failure) -> bool {
    api_code(refusal).is_some_and(api::may_be_held)
}

fn listed(kind: Kind, digest: &str, limit: u32) -> Result<Option<api::Listed>, Failure> {
    look(
        api::list_path(kind),
        vec![
            parameter("limit", limit.to_string()),
            // Only the names and the state are read, and the files are most of the answer.
            parameter("files", "false".to_owned()),
        ],
        digest,
        None,
    )
}

fn queued(kind: Kind, digest: &str, queued_id: Option<&str>) -> Result<Option<String>, Failure> {
    let which = queued_id.map_or_else(
        || parameter("limit", api::PARKED_LIMIT.to_string()),
        |id| parameter("id", id.to_owned()),
    );
    look(
        api::QUEUED_PATH,
        vec![parameter("type", api::queue_type(kind).to_owned()), which],
        digest,
        queued_id,
    )
    .map(|entry| entry.map(|entry| entry.id))
}

/// One list read for one entry. TorBox answers a list that holds nothing with
/// `ITEM_NOT_FOUND`, which here is an answer and not a refusal.
fn look(
    path: &str,
    mut query: Vec<RequestQuery>,
    digest: &str,
    queued_id: Option<&str>,
) -> Result<Option<api::Listed>, Failure> {
    // The lists are cached at TorBox, and a cached list is exactly the one that cannot contain
    // the job created a second ago.
    query.push(parameter("bypass_cache", "true".to_owned()));
    match call("GET", path, &query, None, &[]) {
        Ok(body) => api::find_listed(&body, digest, queued_id)
            .map_err(|_| refuse(messages::INVALID_RESPONSE, FailureKind::Permanent)),
        Err(failure) if holds_nothing(&failure) => Ok(None),
        Err(failure) => Err(failure),
    }
}

fn holds_nothing(failure: &Failure) -> bool {
    api_code(failure) == Some("ITEM_NOT_FOUND")
}

fn parameter(name: &str, value: String) -> RequestQuery {
    RequestQuery {
        name: name.to_owned(),
        value_template: value,
    }
}
