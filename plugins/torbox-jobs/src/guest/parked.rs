//! Where a job is that is known by its digest alone: started, parked or gone (RD-1660-05), and
//! whether TorBox has room for one more (RD-1680-01).

use super::{
    Failure, FailureKind, Kind, RemoteHandle, RequestQuery, api, call, handle_for, messages,
    refuse, source,
};

/// The handle of a parked job: the queue's number, and the digest it is followed by.
pub(super) fn parked_handle(
    account_id: &str,
    queued_id: String,
    parked: &api::Parked,
) -> RemoteHandle {
    RemoteHandle {
        remote_id: queued_id,
        account_id: account_id.to_owned(),
        job_state: Some(parked.job_state()),
    }
}

pub(super) fn parked_of(handle: &RemoteHandle) -> Option<api::Parked> {
    api::Parked::parse(handle.job_state.as_deref()?)
}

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
    look_around(kind, digest, queued_id, limit).map(|(place, _)| place)
}

/// [`locate`], and how many jobs of this kind the queue held, as far as it was read.
fn look_around(
    kind: Kind,
    digest: &str,
    queued_id: Option<&str>,
    limit: u32,
) -> Result<(Whereabouts, usize), Failure> {
    if let Some(job) = listed(kind, digest, limit)?.filter(|job| !job.ended) {
        return Ok((Whereabouts::Started(job.id), 0));
    }
    let queue = queued(kind, digest, queued_id)?;
    if let Some(entry) = queue.entry {
        return Ok((Whereabouts::Queued(entry.id), queue.listed));
    }
    let place = match listed(kind, digest, limit)? {
        Some(job) if job.ended => Whereabouts::Ended(job.id),
        Some(job) => Whereabouts::Started(job.id),
        None => Whereabouts::Nowhere,
    };
    Ok((place, queue.listed))
}

/// What the account holds for a content key.
enum Held {
    Job(RemoteHandle),
    /// No job to follow, and so many parked ones of the kind.
    Nothing {
        kind: Kind,
        parked: usize,
    },
}

/// The job the account holds for this content key and that can be followed, if any.
///
/// One that ended is none: following it would end the new row at once, with the reason of an
/// older attempt (RD-1670-02).
fn held(account_id: &str, content_key: &str, limit: u32) -> Result<Held, Failure> {
    // The key came back out of the host's own row, or was derived just now. It is checked
    // rather than trusted, because what is read out of it decides which endpoint is reached.
    let Some((kind, digest)) = source::split_key(content_key) else {
        return Err(refuse(messages::NOT_A_JOB, FailureKind::Unsupported));
    };
    // A lost submit may just as well have been parked, and a parked job is ours too.
    let (place, parked) = look_around(kind, digest, None, limit)?;
    let job = match place {
        Whereabouts::Started(id) => Some(handle_for(account_id, kind, id)),
        Whereabouts::Queued(id) => {
            api::Parked::new(content_key, None).map(|parked| parked_handle(account_id, id, &parked))
        }
        Whereabouts::Ended(_) | Whereabouts::Nowhere => None,
    };
    Ok(job.map_or(Held::Nothing { kind, parked }, Held::Job))
}

/// What `adopt` answers. A queue at its limit is a wait: a submit now would be refused, and
/// TorBox counts the attempt. Below the limit there is room, and the submit itself finds out;
/// the margin of [`api::QUEUE_FULL_FROM`] is for a create call that was refused already.
pub(super) fn adoptable(
    account_id: &str,
    content_key: &str,
) -> Result<Option<RemoteHandle>, Failure> {
    match held(account_id, content_key, api::ADOPT_LIMIT)? {
        Held::Job(handle) => Ok(Some(handle)),
        Held::Nothing { kind, parked } if holds(kind, parked, api::QUEUE_LIMIT)? => {
            Err(queue_full(None))
        }
        Held::Nothing { .. } => Ok(None),
    }
}

/// What becomes of a create call refused with a word that may mean the content is there: the
/// job that is there, a wait for room in the queue, or the refusal as it was.
///
/// A look that has to wait is a wait for the host as well, which then adopts. The job can be of
/// any age, so the look goes as far back as one for a parked job. A refusal that neither a job
/// nor a full queue explains stays one: nothing says that waiting would change it.
pub(super) fn taken_over(
    account_id: &str,
    content_key: &str,
    refusal: Failure,
    stated: Option<u64>,
) -> Result<RemoteHandle, Failure> {
    let (kind, parked) = match held(account_id, content_key, api::PARKED_LIMIT)? {
        Held::Job(handle) => return Ok(handle),
        Held::Nothing { kind, parked } => (kind, parked),
    };
    if api_code(&refusal).is_some_and(api::may_be_full)
        && holds(kind, parked, api::QUEUE_FULL_FROM)?
    {
        return Err(queue_full(stated));
    }
    Err(refusal)
}

/// Whether the three queues together hold `enough` jobs, given how many of `kind` are parked.
/// The other two are read only as far as they are needed to tell.
fn holds(kind: Kind, parked: usize, enough: usize) -> Result<bool, Failure> {
    let mut parked = parked;
    for other in [Kind::Torrent, Kind::Usenet, Kind::Web] {
        if other == kind {
            continue;
        }
        let missing = enough.saturating_sub(parked);
        if missing == 0 {
            break;
        }
        // Asked for its length alone; an entry is not looked for.
        parked += look(
            api::QUEUED_PATH,
            vec![
                parameter("type", api::queue_type(other).to_owned()),
                parameter("limit", missing.to_string()),
            ],
            "",
            None,
        )?
        .listed;
    }
    Ok(parked >= enough)
}

/// The refusal the host waits out, for as long as TorBox said or else a fixed pause.
fn queue_full(stated: Option<u64>) -> Failure {
    refuse(
        messages::QUEUE_FULL,
        FailureKind::Transient(Some(stated.unwrap_or(api::QUEUE_FULL_SECONDS))),
    )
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
    .map(|look| look.entry)
}

fn queued(kind: Kind, digest: &str, queued_id: Option<&str>) -> Result<api::Look, Failure> {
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
) -> Result<api::Look, Failure> {
    // The lists are cached at TorBox, and a cached list is exactly the one that cannot contain
    // the job created a second ago.
    query.push(parameter("bypass_cache", "true".to_owned()));
    match call("GET", path, &query, None, &[]) {
        Ok(body) => api::find_listed(&body, digest, queued_id)
            .map_err(|_| refuse(messages::INVALID_RESPONSE, FailureKind::Permanent)),
        Err(failure) if holds_nothing(&failure) => Ok(api::Look {
            entry: None,
            listed: 0,
        }),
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
