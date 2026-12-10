//! The ceiling on a token's two limits, its call limit and its expiry (RD-1560-02).
//!
//! [`super::within_grant`] keeps a token from handing out an area it does not hold; this keeps
//! it from handing out more calls or more time than it has. Without it, a limited `api:secrets`
//! token that expires tomorrow minted a successor without either, and lifted its own limit
//! through `PUT /api-tokens/{id}/limits`. Two rules:
//!
//! - A successor a token mints has at most the minting token's call limit and expires no later.
//! - A token never loosens a call limit, its own or another's; that takes a session.
//!
//! Only a token actor is limited. A session, and a caller on this machine while the login is
//! switched off, is the administrator, as for the areas.

use crate::{ApiError, AppState, audit::Actor};

/// The two limits of the token acting on a request.
#[derive(Clone, Copy, Debug)]
pub(super) struct IssuerLimits {
    pub(super) calls_per_minute: Option<u32>,
    pub(super) expires_at: Option<rd_core::Timestamp>,
}

/// The acting token's own limits, or `None` when the actor is no token.
///
/// A token actor whose row is not among the API tokens any more -- revoked while this request
/// ran -- is refused: what it may hand out cannot be told, and an unknown grant covers nothing.
pub(super) async fn acting_token(
    state: &AppState,
    actor: &Actor,
) -> Result<Option<IssuerLimits>, ApiError> {
    if actor.kind != rd_core::AuditActorKind::Token {
        return Ok(None);
    }
    let id = actor
        .id
        .as_deref()
        .and_then(|id| id.parse::<rd_core::CaptureTokenId>().ok());
    let token = match id {
        Some(id) => state
            .database
            .list_capture_tokens(&super::api_token_scopes())
            .await?
            .into_iter()
            .find(|token| token.id == id),
        None => None,
    };
    match token {
        Some(token) => Ok(Some(IssuerLimits {
            calls_per_minute: token.calls_per_minute,
            expires_at: token.expires_at,
        })),
        None => Err(rate_exceeds_grant(None)),
    }
}

/// Refuses a successor with a higher call limit, or a later expiry, than the token minting it.
///
/// "None" is the loosest value of both: a limited issuer cannot mint an unlimited token, and one
/// that expires cannot mint one that never does. Refused, not clamped, like the ranges.
pub(super) fn within_issuer(
    issuer: Option<&IssuerLimits>,
    calls_per_minute: Option<u32>,
    expires_at: Option<rd_core::Timestamp>,
) -> Result<(), ApiError> {
    let Some(issuer) = issuer else {
        return Ok(());
    };
    if let Some(ceiling) = issuer.calls_per_minute
        && calls_per_minute.is_none_or(|asked| asked > ceiling)
    {
        return Err(rate_exceeds_grant(Some(ceiling)));
    }
    if let Some(ceiling) = issuer.expires_at
        && expires_at.is_none_or(|asked| asked > ceiling)
    {
        return Err(ApiError::forbidden(
            "api.token_expiry_exceeds_grant",
            "A token cannot hand out a token that expires later than itself",
        )
        .with_param("expires_at", ceiling.to_rfc3339()));
    }
    Ok(())
}

/// Refuses a token actor that would loosen a call limit: lift it, or raise it.
///
/// Its own or another token's alike: a token that may raise another's limit can mint that
/// other one first, so "only its own" would be no rule at all. Tightening stays open to it.
pub(super) fn may_change_limit(
    actor: &Actor,
    before: Option<u32>,
    after: Option<u32>,
) -> Result<(), ApiError> {
    if actor.kind == rd_core::AuditActorKind::Token && loosens(before, after) {
        return Err(ApiError::forbidden(
            "api.token_limit_needs_session",
            "Only a signed-in session can raise or lift a token's call limit",
        ));
    }
    Ok(())
}

/// Whether `after` is a looser call limit than `before`: none where there was one, or more.
pub(super) fn loosens(before: Option<u32>, after: Option<u32>) -> bool {
    match (before, after) {
        (Some(_), None) => true,
        (Some(before), Some(after)) => after > before,
        (None, _) => false,
    }
}

fn rate_exceeds_grant(ceiling: Option<u32>) -> ApiError {
    let error = ApiError::forbidden(
        "api.token_rate_exceeds_grant",
        "A token cannot hand out a higher call limit than its own",
    );
    match ceiling {
        Some(ceiling) => error.with_param("max", ceiling),
        None => error,
    }
}
