//! The last step of the online check: the hoster's own plugin, without an account (RD-1640-02).
//!
//! Whether a file is still there needs no account at most hosters, so a link no account could
//! answer about is asked of the hoster itself -- while the setting `check_links_at_hoster` is
//! on, because the hoster sees this machine's address then. The answer is about the file and
//! nothing else: the link's provider, its accounts and their holds stay as they are, and the
//! download goes the way it would have gone. What this step cannot answer either is unknown.

use std::sync::PoisonError;

use super::*;

/// The setting that allows the check at the hoster; on unless somebody switched it off.
const SETTING: &str = "check_links_at_hoster";

/// A hoster link no account could answer about.
pub(super) struct Unanswered {
    pub(super) candidate: LinkCandidate,
    /// Why, when an account was asked; `None` for a link no account covers.
    pub(super) message: Option<rd_core::CandidateMessage>,
}

/// How many jobs may be in the check at the hosters, nearly all of them waiting for their turn.
/// A job beyond that keeps its place among the check jobs until one of these is over, so that a
/// flood of hand-overs still fills the queue instead of the memory.
const JOBS_AT_HOSTERS: usize = 64;

/// One lock a hoster, so that two check jobs never ask the same one side by side.
pub(super) struct HosterTurns {
    turns: std::sync::Mutex<HashMap<rd_core::PluginId, Arc<tokio::sync::Mutex<()>>>>,
    /// The [`JOBS_AT_HOSTERS`].
    jobs: tokio::sync::Semaphore,
}

impl Default for HosterTurns {
    fn default() -> Self {
        Self {
            turns: std::sync::Mutex::default(),
            jobs: tokio::sync::Semaphore::new(JOBS_AT_HOSTERS),
        }
    }
}

impl HosterTurns {
    fn of(&self, plugin: rd_core::PluginId) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(turns.entry(plugin).or_default())
    }
}

impl LinkCheckService {
    /// Asks the hosters about `open`, each hoster's links one after the other and the hosters
    /// beside each other, and records every link.
    ///
    /// `place` is the job's place among the check jobs. It is given back before the wait for a
    /// hoster's turn, so a hoster that is slow or silent holds up its own links and no others;
    /// at work are then, beside the check jobs, one job a hoster at most.
    pub(super) async fn check_at_hosters(
        &self,
        open: Vec<Unanswered>,
        hints: &HashMap<CandidateId, link_check_cache::CacheHint>,
        place: OwnedSemaphorePermit,
    ) {
        if open.is_empty() {
            return;
        }
        let allowed = self.may_ask_hosters().await;
        let resolvers = self.inner.scheduler.resolvers();
        let mut by_plugin: HashMap<rd_core::PluginId, Vec<Unanswered>> = HashMap::new();
        for link in open {
            let plugin = allowed
                .then(|| resolvers.free_resolver_plugin(&link.candidate.url))
                .flatten();
            match plugin {
                Some(plugin) => by_plugin.entry(plugin).or_default().push(link),
                None => {
                    let hint = hints.get(&link.candidate.id);
                    self.record_open(link, None, hint).await;
                }
            }
        }
        if by_plugin.is_empty() {
            return;
        }
        // Taken before the place is given back; whoever holds one never waits for a place, so
        // the two cannot block each other. An error would mean a closed semaphore; nobody closes it.
        let _at_hosters = self.inner.hoster_turns.jobs.acquire().await;
        drop(place);
        let mut tasks = tokio::task::JoinSet::new();
        for (plugin, links) in by_plugin {
            let service = self.clone();
            let resolvers = resolvers.clone();
            let hints: Vec<Option<link_check_cache::CacheHint>> = links
                .iter()
                .map(|link| hints.get(&link.candidate.id).cloned())
                .collect();
            tasks.spawn(async move {
                let turn = service.inner.hoster_turns.of(plugin);
                let _turn = turn.lock().await;
                // Asked again: the wait may have been long, and the setting may have gone off.
                if !service.may_ask_hosters().await {
                    for (link, hint) in links.into_iter().zip(hints) {
                        service.record_open(link, None, hint.as_ref()).await;
                    }
                    return;
                }
                let urls = links
                    .iter()
                    .map(|link| link.candidate.url.clone())
                    .collect();
                let answers = resolvers.check_without_account(plugin, urls).await;
                for ((link, answer), hint) in links.into_iter().zip(answers).zip(hints) {
                    service.record_open(link, Some(answer), hint.as_ref()).await;
                }
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Err(error) = joined {
                tracing::warn!(%error, "a link check at a hoster ended without its result");
            }
        }
    }

    /// Records one link with the hoster's answer when that is a clear one, and otherwise as
    /// unknown with the reason it already has.
    async fn record_open(
        &self,
        link: Unanswered,
        answer: Option<LinkCheckResult>,
        hint: Option<&link_check_cache::CacheHint>,
    ) {
        let Unanswered { candidate, message } = link;
        if let Some(answer) = answer.filter(|answer| answer.status != LinkStatus::Unknown) {
            self.record_with_cache(&candidate, Some(answer), None, hint, None)
                .await;
            return;
        }
        match message {
            Some(message) => {
                let unknown = unknown_result(&candidate);
                self.record_with_cache(&candidate, Some(unknown), Some(message), hint, None)
                    .await;
            }
            None => self.mark_unsupported(&candidate, hint).await,
        }
    }

    /// Read for each check, and again when its turn at the hoster has come, so that switching it
    /// takes effect on the next run at a hoster. A database that does not answer reads as "off":
    /// no request goes out that somebody may have forbidden.
    async fn may_ask_hosters(&self) -> bool {
        self.inner
            .database
            .service_setting_field::<bool>(SETTING)
            .await
            .is_ok_and(|allowed| allowed.unwrap_or(true))
    }
}

/// The answer that says nothing about the file.
pub(super) fn unknown_result(candidate: &LinkCandidate) -> LinkCheckResult {
    LinkCheckResult {
        url: candidate.url.clone(),
        status: LinkStatus::Unknown,
        file_name: None,
        size: None,
        media: None,
    }
}
