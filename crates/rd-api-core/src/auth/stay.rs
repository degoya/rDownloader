//! Sessions that stay signed in: the renewal of their mark, and what a copied one leads to
//! (RD-1750-05). The rules of the marks are `rd_db`'s `session_marks`.

use super::*;

/// When a copied session was found, until somebody who signed in has read the notice.
const COPIED_SETTING: &str = "auth.copied_session";

/// What a renewal comes to for a session that is still good.
pub struct Renewed {
    /// Whether the session stays signed in at all; any other is left alone.
    pub stays: bool,
    /// The new mark's cookie, when one was due.
    pub cookie: Option<header::HeaderValue>,
}

/// The digest of this request's session cookie, never of a bearer.
#[must_use]
pub fn cookie_digest(headers: &HeaderMap) -> Option<String> {
    cookie_token(headers).map(digest_of)
}

impl AuthService {
    /// The live session a digest opens.
    ///
    /// Served as a request (`reading` is [`Reading::Use`]), the first use of a mark that was
    /// handed out puts it in force, and one replaced long ago ends the session. A re-check
    /// leads to neither.
    pub(super) async fn opened_by(
        &self,
        state: &AppState,
        digest: &str,
        reading: Reading,
    ) -> Option<rd_core::SessionMark> {
        let mark = match state
            .database
            .session_mark(digest, self.session_limits())
            .await
        {
            Ok(mark) => mark?,
            Err(error) => {
                tracing::warn!(error = %error, "could not read the session store");
                return None;
            }
        };
        if reading == Reading::Use {
            match mark.state {
                rd_core::MarkState::Issued => {
                    if let Err(error) = state.database.use_session_mark(digest.to_owned()).await {
                        // The mark stays handed out and the next request tries again.
                        tracing::warn!(error = %error, "could not put a session mark in force");
                    }
                }
                rd_core::MarkState::Copied => {
                    self.end_copied(state, mark.session.id, "replaced_mark")
                        .await;
                }
                _ => {}
            }
        }
        mark.state.opens().then_some(mark)
    }

    /// Records the use of a session, unless the stored moment is less than a minute old.
    pub(super) async fn touch(&self, state: &AppState, session: &rd_core::Session) {
        let stale = rd_core::Timestamp::now() - session.last_used_at
            > rd_core::SignedDuration::from_secs(rd_db::SESSION_TOUCH_INTERVAL_SECONDS);
        if stale && let Err(error) = state.database.touch_session(session.id).await {
            // Losing the timestamp costs accuracy in the inventory and nothing else, so it
            // must not cost the request its authentication.
            tracing::warn!(error = %error, "could not record session use");
        }
    }

    /// Hands the browser a new mark for its session when one is due.
    ///
    /// By cookie only: whoever sends the value as a bearer keeps it somewhere this cannot
    /// replace it. A session that does not stay signed in is not even touched, or an open tab
    /// would keep it past its idle limit. `None` when the cookie opens no session.
    ///
    /// # Errors
    ///
    /// The store's error, and `400 auth.session_create_failed` as in [`Self::open_session`].
    pub async fn renew_session(
        &self,
        state: &AppState,
        headers: &HeaderMap,
    ) -> Result<Option<Renewed>, ApiError> {
        let Some(digest) = cookie_digest(headers) else {
            return Ok(None);
        };
        let Some(mark) = self.opened_by(state, &digest, Reading::Use).await else {
            return Ok(None);
        };
        if !mark.session.stays || !self.session_limits().stay_signed_in {
            return Ok(Some(Renewed {
                stays: false,
                cookie: None,
            }));
        }
        self.touch(state, &mark.session).await;
        let token = new_token();
        let cookie = match state
            .database
            .issue_session_mark(digest, digest_of(&token))
            .await?
        {
            rd_core::MarkIssue::NotDue => None,
            rd_core::MarkIssue::Issued => {
                Some(self.cookie_header(state, &token, stay_seconds()).await?)
            }
            rd_core::MarkIssue::Ended(id) => {
                self.note_copied(state, id, "unused_marks").await;
                return Ok(None);
            }
        };
        Ok(Some(Renewed {
            stays: true,
            cookie,
        }))
    }

    /// Ends the session a digest belongs to, wherever that mark stands, and answers with it.
    ///
    /// For a sign-out and for the sign-in that replaces it. A mark that opens nothing any more
    /// says that the browser fell behind another holder: that is a copied session too, and
    /// without this whoever renewed first would outlive the sign-in of the one it was taken from.
    pub(super) async fn end_behind(
        &self,
        state: &AppState,
        digest: &str,
    ) -> Result<Option<rd_core::SessionId>, ApiError> {
        let Some(mark) = state
            .database
            .session_mark(digest, self.session_limits())
            .await?
        else {
            return Ok(None);
        };
        let id = mark.session.id;
        if mark.state.opens() {
            state.database.revoke_session(id).await?;
        } else {
            self.end_copied(state, id, "replaced_mark").await;
        }
        Ok(Some(id))
    }

    /// Ends a session two hold. Only the call that ends it leaves the record.
    async fn end_copied(&self, state: &AppState, id: rd_core::SessionId, reason: &str) {
        match state.database.revoke_session(id).await {
            Ok(true) => self.note_copied(state, id, reason).await,
            Ok(false) => {}
            Err(error) => {
                tracing::error!(error = %error, "a copied session could not be ended");
            }
        }
    }

    /// Records that a copied session was ended, and leaves the notice for the next sign-in.
    async fn note_copied(&self, state: &AppState, id: rd_core::SessionId, reason: &str) {
        tracing::warn!(
            session = %id,
            reason,
            "a session was ended because its cookie was used in two places"
        );
        crate::audit::record(
            state,
            crate::audit::AuditEvent::success(rd_core::AuditAction::SessionRevoked)
                .actor(crate::audit::Actor::system())
                .target("session", id)
                .detail("scope", "copied")
                .detail("reason", reason),
        )
        .await;
        let now = rd_core::Timestamp::now().to_rfc3339();
        if let Err(error) = state
            .database
            .set_setting(COPIED_SETTING.to_owned(), now.into())
            .await
        {
            tracing::warn!(error = %error, "could not keep the notice of a copied session");
        }
    }

    /// When a copied session was ended that nobody has read about yet.
    pub async fn copied_session_at(
        &self,
        state: &AppState,
    ) -> Result<Option<rd_core::Timestamp>, ApiError> {
        Ok(state
            .database
            .get_setting(COPIED_SETTING)
            .await?
            .and_then(|value| value.as_str()?.parse().ok()))
    }

    /// The notice of a copied session was read.
    pub async fn dismiss_copied(&self, state: &AppState) -> Result<(), ApiError> {
        state
            .database
            .set_setting(COPIED_SETTING.to_owned(), serde_json::Value::Null)
            .await?;
        Ok(())
    }

    /// Applies new session limits to every following request, existing sessions included.
    ///
    /// Taking away the choice to stay signed in makes the sessions that did ordinary ones, for
    /// good. Giving it back does that first, in case it failed then: none may come back to life.
    pub async fn apply_session_limits(
        &self,
        state: &AppState,
        limits: rd_core::SessionLimits,
    ) -> Result<(), ApiError> {
        let allowed = self.session_limits().stay_signed_in;
        if limits.stay_signed_in && !allowed {
            state.database.end_staying_sessions().await?;
        }
        self.set_session_limits(limits);
        if !limits.stay_signed_in {
            state.database.end_staying_sessions().await?;
        }
        Ok(())
    }
}

/// How long a browser is asked to keep the cookie of a session that stays signed in.
pub(super) fn stay_seconds() -> u64 {
    rd_core::STAY_UNUSED.as_secs().unsigned_abs()
}

/// A new bearer: 256 random bits.
pub(super) fn new_token() -> String {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
