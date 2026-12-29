//! What the service made of links the agent handed over.

use serde::Deserialize;

use super::{Detail, ServiceRefusal};

/// The code with which the intake says that the links named a page whose releases wait for a
/// choice in the LinkGrabber (RD-1170-03).
const PICK_WAITING: &str = "site_rules.pick_waiting";

/// What the service made of links handed to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Submitted {
    /// They are in the LinkGrabber.
    Added,
    /// They named a page whose releases -- this many -- wait for a choice in the LinkGrabber
    /// (RD-1190-17). A success: the list is on the board, and repeating the hand-over only
    /// lists the page again.
    PickWaiting(u32),
    /// They are in the LinkGrabber and would have started by themselves, but this agent was
    /// paired without queue control (RD-1730-04).
    StartWithheld,
}

/// The part of the intake's answer the agent reads.
#[derive(Default, Deserialize)]
struct Answer {
    #[serde(default)]
    start_withheld: bool,
}

impl Submitted {
    /// What an accepted hand-over came to. The links are stored by then, so an answer that cannot
    /// be read, or one of an older service, is a plain success.
    pub(super) async fn of(response: reqwest::Response) -> Self {
        let answer: Answer = response.json().await.unwrap_or_default();
        if answer.start_withheld {
            Self::StartWithheld
        } else {
            Self::Added
        }
    }

    /// The notification a page waiting for a choice gets; `None` for links that were added,
    /// which the intake event announces.
    pub(crate) fn notice(self) -> Option<String> {
        match self {
            Self::Added => None,
            Self::StartWithheld => Some(
                "Click'n'Load links wait in the LinkGrabber: pair this agent again with \"May \
                 control the queue\" to let them start by themselves"
                    .to_owned(),
            ),
            Self::PickWaiting(1) => {
                Some("A page lists 1 release; choose it in rDownloader's LinkGrabber".to_owned())
            }
            Self::PickWaiting(count) => Some(format!(
                "A page lists {count} releases; choose them in rDownloader's LinkGrabber"
            )),
        }
    }
}

/// How many releases wait for a choice, when the refusal is the intake's `pick_waiting`
/// (RD-1190-17). The status must be a client error and the code exactly that one; the count
/// is read from the answer's `params` and is 0 when it cannot be.
pub(super) fn pick_waiting(error: &anyhow::Error) -> Option<u32> {
    let refusal = error.downcast_ref::<ServiceRefusal>()?;
    if !refusal.status().is_client_error() || refusal.code() != Some(PICK_WAITING) {
        return None;
    }
    let Detail::Text(body) = refusal.detail() else {
        return Some(0);
    };
    let entries = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|body| body.get("params")?.get("entries")?.as_str()?.parse().ok());
    Some(entries.unwrap_or(0))
}
