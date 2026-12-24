//! Where a job is that is known by its digest alone: started, parked or gone (RD-1660-05).

use super::{Failure, FailureKind, Kind, RequestQuery, api, call, messages, refuse};

/// Where TorBox holds a job.
pub(super) enum Whereabouts {
    /// In the kind's list, under this identifier.
    Started(String),
    /// In the queue, under this one.
    Queued(String),
    Nowhere,
}

/// Looks for a job in the kind's list, then in the queue, then in the list again.
///
/// The third look is for a job TorBox starts between the first two: it is in neither answer,
/// and calling it gone would end a job that has just begun, or submit it a second time. The
/// usual cases cost one request (started) or two (parked).
pub(super) fn locate(
    kind: Kind,
    digest: &str,
    queued_id: Option<&str>,
    limit: u32,
) -> Result<Whereabouts, Failure> {
    if let Some(id) = started(kind, digest, limit)? {
        return Ok(Whereabouts::Started(id));
    }
    if let Some(id) = queued(kind, digest, queued_id)? {
        return Ok(Whereabouts::Queued(id));
    }
    Ok(started(kind, digest, limit)?.map_or(Whereabouts::Nowhere, Whereabouts::Started))
}

fn started(kind: Kind, digest: &str, limit: u32) -> Result<Option<String>, Failure> {
    look(
        api::list_path(kind),
        vec![
            parameter("limit", limit.to_string()),
            // Only the names are read, and the files are most of the answer.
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
}

/// One list read for one entry. TorBox answers a list that holds nothing with
/// `ITEM_NOT_FOUND`, which here is an answer and not a refusal.
fn look(
    path: &str,
    mut query: Vec<RequestQuery>,
    digest: &str,
    queued_id: Option<&str>,
) -> Result<Option<String>, Failure> {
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
    failure
        .params
        .iter()
        .any(|(name, value)| name == "api_code" && value == "ITEM_NOT_FOUND")
}

fn parameter(name: &str, value: String) -> RequestQuery {
    RequestQuery {
        name: name.to_owned(),
        value_template: value,
    }
}
