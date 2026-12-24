//! Priority-ordered NNTP pool: reusable authenticated connections per server, each carrying
//! more than one request at a time.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use tokio::sync::{Mutex, Notify, Semaphore};

use crate::{
    DecodedArticle, NntpServerConfig,
    connections::{FileGauge, ServerGauge},
    decode_yenc,
};

mod fetch_error;
mod in_step;
mod line;
pub(crate) mod login;
mod slot;

pub use fetch_error::FetchError;

use line::{Line, Outcome};
use login::{LoginGate, LoginRefused};

/// `BODY` commands kept in flight on one connection at a time.
///
/// SABnzbd's `DEF_PIPELINING_REQUESTS` (`sabnzbd/constants.py:124`), the value it gives every
/// newly configured server. Two is what hides the round trip: while the server is still
/// sending one body the next command is already on its way, so the connection never idles
/// between articles. More buys nothing anyone has measured and costs memory per connection -
/// every request in flight is a whole article held at the receiver - and servers cap the
/// pipeline depth they accept. Not a setting on purpose: a number nobody can reason about
/// from the interface is a number nobody should be asked for.
pub(crate) const PIPELINE_DEPTH: usize = 2;

/// Attempts one server gets for one article before the pool gives up on it.
///
/// SABnzbd's default number of retries per server, and the reason its downloads survive a
/// provider that answers `400 Archive server temporarily offline.` to a quarter of all
/// commands: it asks again instead of writing a hole (RD-108-29). Everything transient
/// counts against this budget - a refusal about the server, a line that broke, a body whose
/// checksum does not match.
const ARTICLE_ATTEMPTS: usize = 3;

/// The first wait after a transient answer, in milliseconds; it doubles per attempt up to
/// [`MAX_BACKOFF_MS`].
const BACKOFF_MS: u64 = 250;
/// The longest wait between attempts, in milliseconds.
const MAX_BACKOFF_MS: u64 = 2_000;

/// Passes through the request loop that cost no attempt: the confirmation read a refusal
/// needs (RD-108-27) and a line that lost its answer to an earlier request. Bounded as well,
/// so no server can keep a request spinning in here.
const MAX_PASSES: usize = 3 * ARTICLE_ATTEMPTS;

/// Decoded article plus the number of prioritized servers tried.
pub struct PooledArticle {
    pub article: DecodedArticle,
    pub attempts: u32,
}

/// Priority-ordered NNTP pool with reusable authenticated connections per server.
#[derive(Clone)]
pub struct NntpPool {
    servers: Arc<Vec<ServerPool>>,
    max_parallel: usize,
}

impl NntpPool {
    /// Creates a lazy pool. Connections open on first use and never exceed server limits.
    pub fn new(configs: Vec<NntpServerConfig>) -> Result<Self> {
        Self::with_connection_cap(configs, None)
    }

    /// Like [`Self::new`], with `cap` bounding the connections to any one server below its
    /// own limit; `None` leaves every server at its limit (RD-108-25).
    pub(crate) fn with_connection_cap(
        configs: Vec<NntpServerConfig>,
        cap: Option<usize>,
    ) -> Result<Self> {
        Self::metered(
            configs.into_iter().map(|config| (config, None)).collect(),
            cap,
        )
    }

    /// Like [`Self::with_connection_cap`], each server with the counter its article bodies
    /// are added to (RD-1100-05); `None` counts nothing for that server.
    pub fn metered(
        configs: Vec<(NntpServerConfig, Option<Arc<AtomicU64>>)>,
        cap: Option<usize>,
    ) -> Result<Self> {
        Self::gauged(
            configs
                .into_iter()
                .map(|(config, traffic)| PoolServer {
                    config,
                    traffic,
                    gauge: None,
                    login: None,
                })
                .collect(),
            cap,
        )
    }

    /// Like [`Self::metered`], each server also with the gauge its busy lines are counted on
    /// (RD-1270-21).
    pub(crate) fn gauged(configs: Vec<PoolServer>, cap: Option<usize>) -> Result<Self> {
        if configs.is_empty() {
            bail!("no enabled NNTP server is configured");
        }
        let mut max_parallel = 0_usize;
        let mut servers = Vec::with_capacity(configs.len());
        for PoolServer {
            config,
            traffic,
            gauge,
            login,
        } in configs
        {
            if config.max_connections == 0 {
                bail!("NNTP server connection limit is zero");
            }
            let connections = cap.map_or(usize::from(config.max_connections), |cap| {
                usize::from(config.max_connections).min(cap.max(1))
            });
            max_parallel = max_parallel
                .checked_add(connections)
                .context("NNTP connection limit overflow")?;
            if let Some(gauge) = &gauge {
                gauge.set_limit(connections);
            }
            let login = login.unwrap_or_else(|| {
                let credentials = config.username.is_some();
                Arc::new(LoginGate::new(config.host.clone(), credentials, None))
            });
            servers.push(ServerPool::new(config, connections, traffic, gauge, login));
        }
        Ok(Self {
            servers: Arc::new(servers),
            max_parallel,
        })
    }

    /// Connections the pool may hold open across all configured endpoints.
    #[must_use]
    pub fn max_parallel(&self) -> usize {
        self.max_parallel
    }

    /// Article requests worth keeping in flight at once.
    ///
    /// The highest-priority server's connections, each carrying [`PIPELINE_DEPTH`] - not the
    /// sum over every server. [`Self::fetch_decoded`] tries the servers in order and reaches a
    /// backup only for an article the primary refused, so requests beyond what the primary can
    /// carry would not go to the backups; they would queue in memory, each one a decoded
    /// article held until its turn. A primary plus three block accounts at twenty connections
    /// each would otherwise hold 160 articles in RAM for no throughput at all. Read from the
    /// depth in force: a server down to one command per connection (RD-108-27) gets a window
    /// of one per connection, so no request is marked `Downloading` only to wait for a line.
    #[must_use]
    pub fn max_parallel_requests(&self) -> usize {
        self.servers.first().map_or(0, |server| {
            server
                .connections
                .saturating_mul(server.depth.load(Ordering::Acquire))
        })
    }

    /// Number of priority/fallback endpoints attempted for an unavailable article.
    #[must_use]
    pub(crate) fn server_count(&self) -> usize {
        self.servers.len()
    }

    /// Commands one connection to the server at `index` may carry at once, right now.
    #[cfg(test)]
    pub(crate) fn pipeline_depth(&self, index: usize) -> usize {
        self.servers[index].depth.load(Ordering::Acquire)
    }

    /// Retrieves and verifies an article using servers in strict priority order.
    ///
    /// One server that could not answer outweighs every server that said no: a `430` from a
    /// backup account does not turn a primary's `400` into a fact about the article
    /// (RD-108-29).
    pub async fn fetch_decoded(&self, message_id: &str) -> Result<PooledArticle, FetchError> {
        self.fetch_decoded_for(message_id, None).await
    }

    /// [`Self::fetch_decoded`] on behalf of the running file `file` counts its lines on.
    pub(crate) async fn fetch_decoded_for(
        &self,
        message_id: &str,
        file: Option<&Arc<FileGauge>>,
    ) -> Result<PooledArticle, FetchError> {
        let mut failures = Vec::new();
        let mut faulted = false;
        let mut refused: Option<(Vec<String>, Duration)> = None;
        for server in self.servers.iter() {
            match server.article(message_id, file).await {
                Ok(article) => {
                    return Ok(PooledArticle {
                        article,
                        attempts: u32::try_from(failures.len().saturating_add(1))
                            .unwrap_or(u32::MAX),
                    });
                }
                Err(error) => {
                    faulted |= matches!(error, FetchError::ServerFault(_));
                    if let FetchError::LoginRefused {
                        servers,
                        retry_after,
                        ..
                    } = &error
                    {
                        let (names, first) =
                            refused.get_or_insert_with(|| (Vec::new(), *retry_after));
                        names.push(servers.clone());
                        *first = (*first).min(*retry_after);
                    }
                    failures.push(format!("{}: {error}", server.config.host));
                }
            }
        }
        let detail = format!(
            "segment {message_id} failed on every server: {}",
            failures.join("; ")
        );
        // Named before a fault: it is what a person can put right.
        if let Some((names, retry_after)) = refused {
            return Err(FetchError::LoginRefused {
                servers: names.join(", "),
                retry_after,
                detail,
            });
        }
        Err(if faulted {
            FetchError::ServerFault(detail)
        } else {
            FetchError::Unavailable(detail)
        })
    }
}

/// One server a pool is built for, with what it counts on.
pub(crate) struct PoolServer {
    pub(crate) config: NntpServerConfig,
    /// Where its article bodies are added (RD-1100-05).
    pub(crate) traffic: Option<Arc<AtomicU64>>,
    /// Where its busy lines are counted (RD-1270-21).
    pub(crate) gauge: Option<Arc<ServerGauge>>,
    /// Whether it takes its login, shared with the pools before this one (RD-1650-17); `None`
    /// for a pool that stands alone.
    pub(crate) login: Option<Arc<LoginGate>>,
}

struct ServerPool {
    config: NntpServerConfig,
    /// Connections this pool may open to the server.
    connections: usize,
    /// Commands a line may carry at once: [`PIPELINE_DEPTH`], or one once the server has
    /// shown that it does not keep pipelined answers in step (RD-108-27).
    depth: AtomicUsize,
    /// One permit per request the server may see at once: `connections * PIPELINE_DEPTH`.
    requests: Semaphore,
    lines: Mutex<Vec<Arc<Line>>>,
    /// Connections being opened right now; they count against the limit before they exist.
    /// Atomic rather than under `lines`, so the guard that releases one needs no lock in
    /// `Drop` - a connect that is cancelled mid-way must not leak its count.
    connecting: AtomicUsize,
    /// Signalled whenever a line is added, retired or finishes a request, or a connect ends,
    /// for a caller that found every line full while another one was still connecting.
    changed: Notify,
    /// Where the bytes of every body this server sends are added (RD-1100-05).
    traffic: Option<Arc<AtomicU64>>,
    /// Where the lines carrying a request are counted (RD-1270-21).
    gauge: Option<Arc<ServerGauge>>,
    /// How long opening a line may take: [`crate::nntp::CONNECT_TIMEOUT`] (RD-1560-18).
    connect_timeout: Duration,
    /// How long a line may rest and still be used: [`slot::IDLE_LIMIT`] (RD-1650-17).
    idle_limit: Duration,
    /// Whether the server takes the login, and until when it is not asked (RD-1650-17).
    login: Arc<LoginGate>,
}

impl ServerPool {
    fn new(
        config: NntpServerConfig,
        connections: usize,
        traffic: Option<Arc<AtomicU64>>,
        gauge: Option<Arc<ServerGauge>>,
        login: Arc<LoginGate>,
    ) -> Self {
        let depth = in_step::starting_depth(&config);
        Self {
            requests: Semaphore::new(connections.saturating_mul(PIPELINE_DEPTH)),
            connections,
            depth: AtomicUsize::new(depth),
            config,
            lines: Mutex::new(Vec::new()),
            connecting: AtomicUsize::new(0),
            changed: Notify::new(),
            traffic,
            gauge,
            connect_timeout: crate::nntp::CONNECT_TIMEOUT,
            idle_limit: slot::IDLE_LIMIT,
            login,
        }
    }

    /// One decoded article from this server, asked for again while that is worth doing.
    ///
    /// Three kinds of answer end the loop. A body that decodes is the article. A `430` -
    /// confirmed on a line of its own when it was read beside another request, because a
    /// refusal names no message-id and cannot be verified the way a body can - is this
    /// server saying it does not have it. Everything else is transient: the server refused
    /// for its own reasons, the line broke, or the body did not decode. Those cost an
    /// attempt and a short wait, and are asked again on a fresh line, up to
    /// [`ARTICLE_ATTEMPTS`]. What they never do is end as an answer about the article.
    async fn article(
        &self,
        message_id: &str,
        file: Option<&Arc<FileGauge>>,
    ) -> Result<DecodedArticle, FetchError> {
        let _request = self
            .requests
            .acquire()
            .await
            .map_err(|_| FetchError::ServerFault("NNTP pool closed".to_owned()))?;
        // A refusal read on a line that carried another request at the time. It cannot be
        // verified the way a body can - a `430` names no message-id - so it is believed only
        // once the same question, asked on a line of its own, gets the same answer.
        let mut unconfirmed = None;
        let mut faults = 0_usize;
        // The first one, not the last: it names what actually went wrong, where a later
        // attempt often only reports that the server has stopped taking connections since.
        let mut first_fault = String::new();
        for _ in 0..MAX_PASSES {
            if faults >= ARTICLE_ATTEMPTS {
                break;
            }
            let slot = match self.slot(unconfirmed.is_some(), file).await {
                Ok(slot) => slot,
                // A server that will not take another connection right now is as transient
                // as one that answers `400`, and is counted the same way.
                Err(error) => {
                    // Asking again in a moment gets the same answer (RD-1650-17).
                    if let Some(refused) = error.downcast_ref::<LoginRefused>() {
                        return Err(refused.into());
                    }
                    self.count_fault(&mut faults, &mut first_fault, format!("{error:#}"))
                        .await;
                    continue;
                }
            };
            let fault = match slot.line.exchange(message_id).await {
                Outcome::Body { data, named } => {
                    // Counted whether or not it decodes: the server delivered it either way.
                    if let Some(traffic) = &self.traffic {
                        traffic.fetch_add(
                            u64::try_from(data.len()).unwrap_or(u64::MAX),
                            Ordering::Relaxed,
                        );
                    }
                    self.note_naming(&named, message_id);
                    match decode_yenc(&data) {
                        Ok(article) => return Ok(article),
                        // A body that does not decode is a body this server sent wrong: cut
                        // short, or with a checksum that does not match. Asking it again is
                        // what SABnzbd does; writing the hole would leave the repair to PAR2.
                        Err(error) => Some(format!("{error:#}")),
                    }
                }
                Outcome::Unavailable { status, alone } => {
                    if alone || self.depth.load(Ordering::Acquire) == 1 {
                        return Err(FetchError::Unavailable(format!(
                            "NNTP server returned {status:?}"
                        )));
                    }
                    unconfirmed = Some(status);
                    continue;
                }
                Outcome::ServerFault { status } => {
                    self.retire(&slot.line).await;
                    Some(format!("NNTP server returned {status:?}"))
                }
                Outcome::Swapped { answered } => {
                    self.retire(&slot.line).await;
                    // At `debug`: the pipelined requests still in flight when the first one
                    // was caught come back out of step too, and the one line that matters is
                    // `keep_in_step`'s, once per server, naming the first pair (RD-1240-38).
                    tracing::debug!(
                        host = %self.config.host,
                        requested = message_id,
                        answered,
                        "NNTP server answered out of step under pipelining"
                    );
                    self.keep_in_step(&format!(
                        "its answers were out of step: asked for {message_id}, answered {answered}"
                    ));
                    continue;
                }
                // The server closed an idle line while the command was on its way. That says
                // nothing about the article, and a line just opened answers for itself.
                Outcome::Closed(_) if slot.after_rest => {
                    self.retire(&slot.line).await;
                    continue;
                }
                Outcome::Closed(error) | Outcome::Broken(error) => {
                    self.retire(&slot.line).await;
                    Some(format!("{error:#}"))
                }
                // An earlier request took this line down before the answer arrived. It cost
                // nothing and says nothing; a fresh line answers the same question.
                Outcome::Collateral => {
                    self.retire(&slot.line).await;
                    continue;
                }
            };
            drop(slot);
            if let Some(reason) = fault {
                self.count_fault(&mut faults, &mut first_fault, reason)
                    .await;
            }
        }
        if faults > 0 {
            return Err(FetchError::ServerFault(format!(
                "{first_fault} (after {faults} attempts)"
            )));
        }
        if let Some(status) = unconfirmed {
            return Err(FetchError::Unavailable(format!(
                "NNTP server returned {status:?}"
            )));
        }
        Err(FetchError::ServerFault(format!(
            "NNTP connection to {} kept breaking under earlier requests",
            self.config.host
        )))
    }

    /// Books one transient answer against the budget and waits before the next attempt.
    async fn count_fault(&self, faults: &mut usize, first: &mut String, reason: String) {
        // The only place an absorbed refusal is visible. A provider that answers `400` to a
        // quarter of all commands used to show up as missing segments and a broken archive;
        // now it shows up here, and nowhere else, because the retry hides it from the file.
        tracing::debug!(
            host = %self.config.host,
            attempt = *faults + 1,
            reason = %reason,
            "NNTP request failed transiently; asking this server again"
        );
        if *faults == 0 {
            *first = reason;
        }
        *faults += 1;
        if *faults < ARTICLE_ATTEMPTS {
            tokio::time::sleep(backoff(*faults)).await;
        }
    }
}

/// The wait before attempt `attempt + 1`, doubling and capped: `rd_core`'s one backoff.
fn backoff(attempt: usize) -> Duration {
    let attempt = u32::try_from(attempt).unwrap_or(u32::MAX);
    Duration::from_millis(rd_core::exponential_backoff(
        attempt,
        BACKOFF_MS,
        MAX_BACKOFF_MS,
    ))
}
