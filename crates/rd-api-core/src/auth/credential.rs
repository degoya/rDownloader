//! What the credential on a request is, read once (RD-1560-26).
//!
//! The policy middleware and an event stream's re-check asked the same two stores the same
//! question, each in its own copy: the stream's copy read the scopes without touching the
//! session, the token's last use or the audit log, and otherwise had to agree with the
//! middleware to the letter. [`identify`] is the one reading; [`Credential::scopes`] the one
//! answer to "which scopes does it carry"; what a reading records is the caller's business.

use super::*;

/// The credential behind a request, as [`identify`] found it.
pub enum Credential {
    /// The login is switched off and the request comes from this machine: every caller there
    /// is the administrator, and nobody signed in.
    LoginOff,
    /// A live session, by cookie or bearer.
    Session(rd_core::SessionId),
    /// A live API or capture token.
    Token(TokenIdentity),
    /// No credential, an unknown, revoked or expired one, or a store that could not be read:
    /// a credential nobody can look up grants nothing.
    Nothing,
}

/// A live token as the store knows it: never its bearer value, only the digest it is found by.
pub struct TokenIdentity {
    pub(super) digest: String,
    pub id: rd_core::CaptureTokenId,
    pub label: String,
    /// The scopes as stored, before the implication edges are expanded.
    pub scopes: Vec<String>,
    /// Calls per minute (RD-1200-04); `None` is no limit.
    pub calls_per_minute: Option<u32>,
}

impl Credential {
    /// The scopes this credential carries.
    ///
    /// A session, or a caller on this machine while the login is switched off, holds every
    /// API scope -- that is what an interactive administrator is. A token holds what was minted
    /// into it, expanded through the implication edges, which is where a legacy `api:*` becomes
    /// the full set.
    #[must_use]
    pub fn scopes(&self) -> Vec<rd_core::Scope> {
        match self {
            Self::LoginOff | Self::Session(_) => rd_core::Scope::API.to_vec(),
            Self::Token(token) => rd_core::granted_scopes(token.scopes.iter().map(String::as_str)),
            Self::Nothing => Vec::new(),
        }
    }
}

/// Whether reading a credential counts as its use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reading {
    /// A request being served: a stale session's `last_used_at` advances.
    Use,
    /// An open event stream asking whether its credential still stands: nothing is touched,
    /// so a tab left open does not keep a session alive by being open.
    Recheck,
}

/// Looks the credential on `headers` up, in as few reads as the credential allows.
///
/// A bearer is asked of the token store first: machine clients -- dashboards, scrape targets,
/// MCP assistants -- send tokens, so a token costs one read instead of a session miss and then
/// the token (RD-1560-26). A bearer that is no token is then looked for among the sessions, and
/// a cookie only ever is a session. Bearer wins over a cookie, as in [`session_token`].
/// `from_this_machine` is `client::from_this_machine` of the same request.
pub async fn identify(
    state: &AppState,
    headers: &HeaderMap,
    from_this_machine: bool,
    reading: Reading,
) -> Credential {
    if state.access.auth.disabled_for(from_this_machine) {
        return Credential::LoginOff;
    }
    let Some(token) = session_token(headers) else {
        return Credential::Nothing;
    };
    let digest = digest_of(token);
    if bearer_token(headers).is_some() {
        match state.database.capture_token_identity(&digest).await {
            Ok(Some((id, label, scopes, calls_per_minute))) => {
                return Credential::Token(TokenIdentity {
                    digest,
                    id,
                    label,
                    scopes,
                    calls_per_minute,
                });
            }
            Ok(None) => {}
            // Not a grant: the session store may still know the bearer, and if it does not,
            // a database error grants no more than a missing token does.
            Err(error) => {
                tracing::warn!(error = %error, "could not read token scopes for the policy check");
            }
        }
    }
    match state
        .access
        .auth
        .session_by_digest(state, digest, reading == Reading::Use)
        .await
    {
        Some(session) => Credential::Session(session.id),
        None => Credential::Nothing,
    }
}
