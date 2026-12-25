//! A job TorBox parked instead of starting (RD-1660-05).
//!
//! With every slot taken TorBox accepts the job, answers with a `queued_id` and nothing else
//! that names it, and starts it by itself later. The entry then leaves `queued/getqueued` and
//! appears in the kind's `mylist` under an identifier of its own; nothing published connects
//! the two numbers. What both places carry is the digest, so that is what a parked job is
//! followed by, and it travels in the handle's `job-state` because the host fixes the
//! identifier a submit answered with.

use serde::Deserialize;

use super::{identifier, is_end};
use crate::source::{Kind, content_key, split_key};

/// `GET` here to read the queue, one kind at a time.
pub const QUEUED_PATH: &str = "/queued/getqueued";

/// `POST` here to delete a job that is still parked.
pub const CONTROL_QUEUED_PATH: &str = "/queued/controlqueued";

/// How many entries of the list and the queue are read to find a parked job: TorBox's own
/// default, and the most its queue holds. More than [`super::ADOPT_LIMIT`], because a job that
/// was parked has to be found for as long as it runs and not only seconds after it was created.
pub const PARKED_LIMIT: u32 = 1000;

/// How long a parked job waits between two looks. A slot frees up when another job ends, which
/// is minutes at best.
pub const PARKED_SECONDS: u64 = 300;

/// How many parked jobs TorBox takes, all three kinds together: "You have reached the maximum
/// queued downloads limit of 1000" at each create call.
pub const QUEUE_LIMIT: usize = 1000;

/// From how many parked jobs on a refused create call is put down to a full queue. A little
/// below the limit: TorBox starts jobs between its refusal and the look at the queue.
pub const QUEUE_FULL_FROM: usize = 950;

/// How long a job waits for room in the queue when TorBox names no time. TorBox allows 60
/// create calls an hour, shared by every job that waits.
pub const QUEUE_FULL_SECONDS: u64 = 900;

/// What a parked job's `job-state` starts with, in front of its content key.
const PREFIX: &str = "queued:";

/// What `getqueued` calls each kind.
#[must_use]
pub const fn queue_type(kind: Kind) -> &'static str {
    match kind {
        Kind::Torrent => "torrent",
        Kind::Usenet => "usenet",
        Kind::Web => "webdl",
    }
}

/// A job that was parked when this installation learned of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Parked {
    pub kind: Kind,
    pub digest: String,
}

impl Parked {
    /// The parked job behind a content key. The digest TorBox stated wins over the derived one
    /// when it is one: it is what TorBox will list the job under.
    #[must_use]
    pub fn new(content_key: &str, stated: Option<&str>) -> Option<Self> {
        let (kind, derived) = split_key(content_key)?;
        let digest = stated
            .map(|hash| self::content_key(kind, hash.trim()))
            .and_then(|key| split_key(&key).map(|(_, digest)| digest.to_ascii_lowercase()))
            .unwrap_or_else(|| derived.to_owned());
        Some(Self { kind, digest })
    }

    /// `queued:<kind>:<digest>`, what the host stores and hands back.
    #[must_use]
    pub fn job_state(&self) -> String {
        format!("{PREFIX}{}", content_key(self.kind, &self.digest))
    }

    /// Reads [`Self::job_state`] back; `None` for a job that was never parked.
    #[must_use]
    pub fn parse(job_state: &str) -> Option<Self> {
        let (kind, digest) = split_key(job_state.strip_prefix(PREFIX)?)?;
        Some(Self {
            kind,
            digest: digest.to_owned(),
        })
    }
}

/// `data` of an answer, whatever it is.
#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
}

/// One entry, read for what names it alone. Free values, so that one odd entry does not cost
/// the others.
#[derive(Deserialize)]
struct Named {
    #[serde(default)]
    id: Option<serde_json::Value>,
    #[serde(default)]
    hash: Option<serde_json::Value>,
    #[serde(default)]
    download_state: Option<serde_json::Value>,
}

/// An entry that was looked for and found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listed {
    pub id: String,
    /// TorBox has given the job up; see [`is_end`].
    pub ended: bool,
}

/// What one list answer says about the job that is looked for, and how long the list is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Look {
    pub entry: Option<Listed>,
    pub listed: usize,
}

/// The entry carrying `digest` in a list answer, or, for the queue, of the
/// one numbered `queued_id`. A list, a single entry and `null` are all answers TorBox gives.
///
/// An account can list the same content twice, an older job that ended beside the one that
/// runs. The first that has not ended is the answer, and an ended one only without such.
///
/// # Errors
///
/// When the answer is none of them.
pub fn find_listed(
    body: &[u8],
    digest: &str,
    queued_id: Option<&str>,
) -> Result<Look, serde_json::Error> {
    // The list first and by itself: it can be long, and an untagged enum would buffer it.
    let entries = match serde_json::from_slice::<Answer<Vec<Named>>>(body) {
        Ok(answer) => answer.data.unwrap_or_default(),
        Err(_) => serde_json::from_slice::<Answer<Named>>(body)?
            .data
            .into_iter()
            .collect(),
    };
    let listed = entries.len();
    let mut ended = None;
    for entry in entries {
        let Some(id) = entry.id.as_ref().and_then(identifier) else {
            continue;
        };
        let ours = queued_id == Some(id.as_str())
            || entry
                .hash
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .is_some_and(|hash| hash.trim().eq_ignore_ascii_case(digest));
        if !ours {
            continue;
        }
        let over = entry
            .download_state
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .is_some_and(is_end);
        if !over {
            return Ok(Look {
                entry: Some(Listed { id, ended: false }),
                listed,
            });
        }
        ended.get_or_insert(Listed { id, ended: true });
    }
    Ok(Look {
        entry: ended,
        listed,
    })
}

/// The JSON body that deletes a parked job. The number is sent as one, as it is documented.
#[must_use]
pub fn delete_queued_body(queued_id: &str) -> Vec<u8> {
    let id = queued_id
        .parse::<u64>()
        .map_or_else(|_| serde_json::json!(queued_id), |id| serde_json::json!(id));
    let value = serde_json::json!({ "queued_id": id, "operation": "delete" });
    serde_json::to_vec(&value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Listed, Parked, delete_queued_body, find_listed, queue_type};
    use crate::{
        api::{CreatedJob, JobEntry},
        source::Kind,
    };

    const SHA1: &str = "da39a3ee5e6b4b0d3255bfef95601890afd80709";
    const MD5: &str = "d41d8cd98f00b204e9800998ecf8427e";

    fn listed(body: &Value, digest: &str, queued_id: Option<&str>) -> Option<String> {
        find_listed(body.to_string().as_bytes(), digest, queued_id)
            .expect("an answer")
            .entry
            .map(|entry| entry.id)
    }

    /// The three numbers a create call can answer with stay apart: a parked one never passes
    /// for a job's, and an answer with none names nothing.
    #[test]
    fn a_queued_id_is_never_a_job_id() {
        let parked: CreatedJob =
            serde_json::from_value(json!({"hash": SHA1, "queued_id": 77})).expect("an answer");
        assert_eq!(parked.id(), None);
        assert_eq!(parked.parked_id().as_deref(), Some("77"));
        let nameless: CreatedJob =
            serde_json::from_value(json!({"hash": SHA1, "queued_id": null})).expect("an answer");
        assert_eq!(nameless.id(), None);
        assert_eq!(nameless.parked_id(), None);
    }

    #[test]
    fn a_parked_job_survives_its_job_state() {
        for (kind, digest) in [(Kind::Torrent, SHA1), (Kind::Usenet, MD5), (Kind::Web, MD5)] {
            let key = crate::source::content_key(kind, digest);
            let parked = Parked::new(&key, None).expect("a key of ours");
            assert_eq!(parked.kind, kind);
            assert_eq!(Parked::parse(&parked.job_state()), Some(parked));
            // A job that was started right away is not a parked one.
            assert_eq!(Parked::parse(kind.as_str()), None);
        }
        for foreign in ["queued:", "queued:torrent:../x", "queued:other:00"] {
            assert_eq!(Parked::parse(foreign), None, "{foreign}");
        }
    }

    /// TorBox's own digest is the one its list will carry; anything that is no digest is not.
    #[test]
    fn the_stated_digest_wins_when_it_is_one() {
        let key = format!("web:{MD5}");
        let other = "0123456789ABCDEF0123456789ABCDEF";
        assert_eq!(
            Parked::new(&key, Some(other)).expect("parked").digest,
            other.to_ascii_lowercase()
        );
        for odd in ["", "string", "../../x"] {
            assert_eq!(
                Parked::new(&key, Some(odd)).expect("parked").digest,
                MD5,
                "{odd}"
            );
        }
    }

    #[test]
    fn an_entry_is_found_by_its_digest_or_its_queue_number() {
        let list = json!({"data": [
            {"id": 9, "hash": "0".repeat(40), "files": null},
            {"id": 10, "hash": 5},
            {"id": 4711, "hash": SHA1.to_ascii_uppercase()},
        ]});
        assert_eq!(listed(&list, SHA1, None).as_deref(), Some("4711"));
        assert_eq!(listed(&list, MD5, None), None);
        let one = json!({"data": {"id": 77, "hash": null}});
        assert_eq!(listed(&one, SHA1, Some("77")).as_deref(), Some("77"));
        assert_eq!(listed(&one, SHA1, Some("78")), None);
        assert_eq!(listed(&json!({"data": null}), SHA1, Some("77")), None);
        assert!(find_listed(b"<html>busy</html>", SHA1, None).is_err());
    }

    /// Every entry counts towards the length, ours or not and however odd.
    #[test]
    fn a_look_says_how_long_the_list_is() {
        let length = |body: Value| {
            find_listed(body.to_string().as_bytes(), SHA1, None)
                .expect("an answer")
                .listed
        };
        assert_eq!(length(json!({"data": null})), 0);
        assert_eq!(length(json!({"data": {"id": 77, "hash": SHA1}})), 1);
        assert_eq!(
            length(json!({"data": [{"id": 1, "hash": SHA1}, {"id": null}, {"id": 2}]})),
            3
        );
    }

    #[test]
    fn a_job_that_ended_is_found_only_without_one_that_has_not() {
        let list = |jobs: &[(u64, Value)]| {
            let jobs: Vec<Value> = jobs
                .iter()
                .map(|(id, state)| json!({"id": id, "hash": SHA1, "download_state": state}))
                .collect();
            find_listed(json!({ "data": jobs }).to_string().as_bytes(), SHA1, None)
                .expect("an answer")
                .entry
                .map(|Listed { id, ended }| (id, ended))
        };
        let old = (1, json!("Failed (encrypted)"));
        let older = (2, json!("expired"));
        assert_eq!(
            list(&[old.clone(), older.clone(), (3, json!("downloading"))]),
            Some(("3".to_owned(), false))
        );
        assert_eq!(list(&[old, older]), Some(("1".to_owned(), true)));
        // A state that is missing or none at all says nothing about an end.
        for odd in [Value::Null, json!(5), json!("teleporting")] {
            assert_eq!(list(&[(4, odd)]), Some(("4".to_owned(), false)));
        }
    }

    #[test]
    fn the_queue_is_asked_and_cleared_in_its_own_words() {
        assert_eq!(queue_type(Kind::Torrent), "torrent");
        assert_eq!(queue_type(Kind::Usenet), "usenet");
        assert_eq!(queue_type(Kind::Web), "webdl");
        let body: Value = serde_json::from_slice(&delete_queued_body("77")).expect("a JSON body");
        assert_eq!(body, json!({"queued_id": 77, "operation": "delete"}));
    }

    /// `files` is `null` until a download has finished, which is no reason to lose the entry.
    #[test]
    fn a_job_without_files_yet_is_still_an_entry() {
        let entry: JobEntry =
            serde_json::from_value(json!({"id": 4711, "files": null})).expect("an entry");
        assert!(entry.files.is_empty());
    }
}
