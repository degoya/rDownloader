//! What a pool answers when an article did not arrive (RD-108-29).

use std::time::Duration;

use super::login::LoginRefused;

/// Why an article did not arrive - and whether that says anything about the article.
///
/// The whole point of the type (RD-108-29). Only [`Self::Unavailable`] is a statement about
/// the article, and only it may cost the caller the bytes; [`Self::ServerFault`] means the
/// question was never answered and has to be asked again later.
#[derive(Debug)]
pub enum FetchError {
    /// Every server said it does not have this article.
    Unavailable(String),
    /// At least one server could not answer: a transient status, a connection that broke, a
    /// body that did not decode - each of them already retried.
    ServerFault(String),
    /// At least one server refuses the login and nobody else delivered (RD-1650-17). As with
    /// [`Self::ServerFault`], nothing is known about the article.
    LoginRefused {
        /// The servers' names in the settings, never a login.
        servers: String,
        /// When the first of them is asked again.
        retry_after: Duration,
        detail: String,
    },
}

impl FetchError {
    /// The detail worth logging or putting into a failure message.
    #[must_use]
    pub fn detail(&self) -> &str {
        match self {
            Self::Unavailable(detail)
            | Self::ServerFault(detail)
            | Self::LoginRefused { detail, .. } => detail,
        }
    }
}

impl From<&LoginRefused> for FetchError {
    fn from(refused: &LoginRefused) -> Self {
        Self::LoginRefused {
            servers: refused.server.clone(),
            retry_after: refused.retry_after,
            detail: refused.to_string(),
        }
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.detail())
    }
}

impl std::error::Error for FetchError {}
