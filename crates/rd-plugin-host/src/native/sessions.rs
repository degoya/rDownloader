//! The sign-in an account's calls share (RD-1730-01, #74).
//!
//! A plugin instance lives for one call and forgets everything after it, so a provider whose API
//! hands out a token in its sign-in answer was signed in to once per file, until it refused
//! further attempts. A provider may name where that token stands in the answer (`session_token` in
//! its `[provider]` table); the host then keeps the answer and gives it to the next call that
//! sends the same sign-in.
//!
//! - **Which request** is the sign-in: the one that carries the account's own secret. The plugin
//!   sends it in every call, as it always did, so on a host without this it signs in every time.
//! - **Refused by the provider:** the plugin sends the sign-in again in the same call. The answer
//!   it was given is then dropped, unless another call has already brought a newer one.
//! - **Refused again and again:** an account gets [`RENEWALS`] new sessions an hour this way. After
//!   that the call is given the session it already had and fails with the provider's refusal, so
//!   a provider that takes no session is not signed in to once per file again.
//! - **At the same time:** one call signs in, the others wait and take its answer, a refusal too.
//! - **Whose:** kept per plugin, account and proxy, and only for exactly the same request; a new
//!   password or user name is another request. No other plugin can name it.
//! - **Where:** in memory only. Nothing here implements `Debug`, and the token is masked in the
//!   log lines of the call that was given it.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

use rd_core::{AccountId, Failure};
use rd_plugin_api::{HostHttpRequest, HostHttpResponse};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

/// The longest an answer is kept. A provider ends its session on its own terms and says so; this
/// only keeps a token nobody asks for from staying in memory for good.
const KEPT_AT_MOST: Duration = Duration::from_secs(12 * 60 * 60);
/// How old the answer may be that an account check is given: some providers state the traffic left
/// only in the sign-in answer, and a check is asked for what is true now.
pub(crate) const FRESH_FOR_CHECK: Duration = Duration::from_secs(5 * 60);
/// How many sessions a provider may refuse within [`RENEWALS_WITHIN`] and still get a new one.
/// Three, the number of tries Rapidgator's API description asks programs to stop after.
const RENEWALS: usize = 3;
const RENEWALS_WITHIN: Duration = Duration::from_secs(60 * 60);
/// A sign-in answer is a small document; a larger one is passed on and not kept.
const MAX_KEPT_BYTES: usize = 64 * 1024;
/// The longest value taken for a token.
const MAX_TOKEN_CHARS: usize = 4096;

/// What one plugin call knows of the session it was given.
pub(crate) struct SessionUse {
    plugin_id: String,
    plugin_version: String,
    /// The oldest answer this call may be given.
    max_age: Duration,
    given: Mutex<Given>,
}

#[derive(Default)]
struct Given {
    /// The answer this call holds: asking again means the provider refused it.
    generation: Option<u64>,
    /// Tokens handed to the guest that its log lines must not show yet unmasked.
    tokens: Vec<String>,
}

impl SessionUse {
    pub(crate) fn new(plugin_id: String, plugin_version: String, fresh: bool) -> Arc<Self> {
        Arc::new(Self {
            plugin_id,
            plugin_version,
            max_age: if fresh { FRESH_FOR_CHECK } else { KEPT_AT_MOST },
            given: Mutex::default(),
        })
    }

    pub(super) fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    /// The tokens the call was given since the last time it was asked, for the log's mask.
    pub(crate) fn take_tokens(&self) -> Vec<String> {
        std::mem::take(&mut self.given().tokens)
    }

    fn given(&self) -> std::sync::MutexGuard<'_, Given> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn give(&self, kept: &Kept) -> HostHttpResponse {
        let mut given = self.given();
        given.generation = Some(kept.generation);
        given.tokens.push(kept.token.clone());
        kept.answer.clone()
    }
}

tokio::task_local! {
    /// The plugin call the running request belongs to; unset for the host's own requests.
    static SESSION_USE: Option<Arc<SessionUse>>;
}

/// Runs one plugin request as part of `call`. A task-local, like `with_response_allowance`, so
/// the request type the plugins share stays unchanged.
pub(crate) async fn with_session_use<F: std::future::Future>(
    call: Option<Arc<SessionUse>>,
    request: F,
) -> F::Output {
    SESSION_USE.scope(call, request).await
}

/// The plugin call the running request belongs to.
pub(super) fn running_call() -> Option<Arc<SessionUse>> {
    SESSION_USE.try_with(Clone::clone).ok().flatten()
}

/// A sign-in answer kept for the next call.
struct Kept {
    generation: u64,
    request: [u8; 32],
    answer: HostHttpResponse,
    token: String,
    since: Instant,
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.token.zeroize();
        self.answer.body.zeroize();
    }
}

/// The last sign-in that brought no session, for the calls that waited for it.
struct Refused {
    number: u64,
    request: [u8; 32],
    answer: Result<HostHttpResponse, Failure>,
}

#[derive(Default)]
struct State {
    kept: Option<Kept>,
    refused: Option<Refused>,
    /// When a refused session was given up for a new one, within [`RENEWALS_WITHIN`].
    renewed: Vec<Instant>,
}

impl State {
    /// Whether the session a provider refused may be replaced; counts it if so.
    fn may_renew(&mut self, now: Instant) -> bool {
        self.renewed
            .retain(|at| now.saturating_duration_since(*at) < RENEWALS_WITHIN);
        let may = self.renewed.len() < RENEWALS;
        if may {
            self.renewed.push(now);
        }
        may
    }
}

/// One account's place in the book: whoever holds `state` is signing in.
#[derive(Default)]
struct Slot {
    state: tokio::sync::Mutex<State>,
    /// Sign-ins finished so far, read before waiting for `state`.
    finished: std::sync::atomic::AtomicU64,
}

/// Plugin, its version, account and proxy.
type SlotKey = (String, String, AccountId, Option<String>);

/// Every account's session, for the whole process.
#[derive(Default)]
pub(super) struct Sessions {
    slots: Mutex<HashMap<SlotKey, Arc<Slot>>>,
}

/// The process's book.
pub(super) static SESSIONS: LazyLock<Sessions> = LazyLock::new(Sessions::default);

/// Whose sign-in it is, and which request makes it.
pub(super) struct SignIn<'a> {
    pub call: &'a SessionUse,
    pub account: AccountId,
    pub proxy: Option<String>,
    /// [`fingerprint`] of the request as it goes out.
    pub request: [u8; 32],
    /// Where the token stands in the answer, as the manifest names it.
    pub token_at: &'a str,
}

impl Sessions {
    fn slot(&self, sign_in: &SignIn<'_>) -> Arc<Slot> {
        let key = (
            sign_in.call.plugin_id.clone(),
            sign_in.call.plugin_version.clone(),
            sign_in.account,
            sign_in.proxy.clone(),
        );
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        // A slot in use is locked or shared; one with nothing left to give goes.
        slots.retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot.state.try_lock().map_or(true, |state| {
                    state
                        .kept
                        .as_ref()
                        .is_some_and(|kept| kept.since.elapsed() < KEPT_AT_MOST)
                })
        });
        Arc::clone(slots.entry(key).or_default())
    }

    /// The answer to a sign-in: a kept one, one another call is just bringing, or `send`'s.
    pub(super) async fn sign_in<F>(
        &self,
        sign_in: SignIn<'_>,
        send: F,
    ) -> Result<HostHttpResponse, Failure>
    where
        F: std::future::Future<Output = Result<HostHttpResponse, Failure>>,
    {
        use std::sync::atomic::Ordering;

        let slot = self.slot(&sign_in);
        let before = slot.finished.load(Ordering::SeqCst);
        let mut state = slot.state.lock().await;
        let held = sign_in.call.given().generation;
        if state
            .kept
            .as_ref()
            .is_some_and(|kept| kept.request != sign_in.request)
        {
            // Another password or user name: a session of its own, with its own count.
            *state = State::default();
        }
        let refused = state
            .kept
            .as_ref()
            .is_some_and(|kept| held == Some(kept.generation));
        if refused && state.may_renew(Instant::now()) {
            state.kept = None;
        }
        if let Some(kept) = &state.kept
            && (kept.since.elapsed() < sign_in.call.max_age || held == Some(kept.generation))
        {
            return Ok(sign_in.call.give(kept));
        }
        if let Some(refused) = &state.refused
            && refused.number > before
            && refused.request == sign_in.request
        {
            return refused.answer.clone();
        }
        let answer = send.await;
        let number = slot.finished.fetch_add(1, Ordering::SeqCst) + 1;
        match &answer {
            Ok(response) => match token_in(response, sign_in.token_at) {
                Some(token) => {
                    let kept = Kept {
                        generation: number,
                        request: sign_in.request,
                        answer: response.clone(),
                        token,
                        since: Instant::now(),
                    };
                    sign_in.call.give(&kept);
                    state.kept = Some(kept);
                    state.refused = None;
                    return answer;
                }
                None => state.refused = Some(refusal(number, sign_in.request, &answer)),
            },
            Err(_) => state.refused = Some(refusal(number, sign_in.request, &answer)),
        }
        answer
    }
}

fn refusal(number: u64, request: [u8; 32], answer: &Result<HostHttpResponse, Failure>) -> Refused {
    Refused {
        number,
        request,
        answer: answer.clone(),
    }
}

/// The token at `path` in a successful JSON answer: names joined by dots, each one the key of an
/// object, the last one a string. Nothing else can be read with it.
fn token_in(answer: &HostHttpResponse, path: &str) -> Option<String> {
    if !(200..300).contains(&answer.status) || answer.body.len() > MAX_KEPT_BYTES {
        return None;
    }
    let document: serde_json::Value = serde_json::from_slice(&answer.body).ok()?;
    let token = path
        .split('.')
        .try_fold(&document, |value, name| value.as_object()?.get(name))?
        .as_str()?;
    (!token.trim().is_empty() && token.len() <= MAX_TOKEN_CHARS).then(|| token.to_owned())
}

/// The request as it goes out, credentials filled in, as one number: equal only for the same
/// sign-in with the same user name and password.
pub(super) fn fingerprint(request: &HostHttpRequest) -> [u8; 32] {
    let mut digest = Sha256::new();
    let mut part = |bytes: &[u8]| {
        digest.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
        digest.update(bytes);
    };
    part(request.method.as_bytes());
    part(request.url.as_str().as_bytes());
    for header in &request.headers {
        part(header.name.as_bytes());
        part(header.value_template.as_bytes());
    }
    part(&request.body);
    digest.finalize().into()
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
