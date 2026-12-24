//! Whether a server takes the login it is given (RD-1650-17).
//!
//! A refused login is refused on every connection, and a provider may block an account that
//! keeps trying a wrong one. So the login is tried on one connection first, and once it is
//! refused the server is left alone for [`LOGIN_LOCK`]: its requests end at once, the servers
//! behind it stand in, and afterwards one connection tries again.
//!
//! The lock belongs to the login rather than to a pool: a pool built anew for another reason
//! keeps it ([`Logins`]), and a changed login starts without one.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError},
    time::Duration,
};

use rd_core::UsenetServerId;
use rd_db::Database;
use tokio::time::Instant;

use crate::error::nntp_status;

/// How long a server that refused the login is not asked.
///
/// Long enough that a wrong password is tried a dozen times an hour rather than on every
/// article, short enough that a provider's own mistake costs minutes.
pub(super) const LOGIN_LOCK: Duration = Duration::from_secs(5 * 60);

/// A request that was not sent because its server refuses the login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LoginRefused {
    /// The server's name in the settings; never its user name, nor what it answered, since that
    /// may hold the user name.
    pub(super) server: String,
    /// When the login is tried again.
    pub(super) retry_after: Duration,
}

impl std::fmt::Display for LoginRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} refused the login", self.server)
    }
}

impl std::error::Error for LoginRefused {}

/// Whom a refused login is announced to: the event bus, by the server's row.
#[derive(Clone)]
pub(crate) struct LoginNotice {
    pub(crate) database: Database,
    pub(crate) id: UsenetServerId,
}

/// One server's login, shared by every pool that uses it.
pub(crate) struct LoginGate {
    server: String,
    notice: Option<LoginNotice>,
    lock_for: Duration,
    state: StdMutex<State>,
}

struct State {
    /// Connections signed in right now, over every pool.
    signed_in: usize,
    /// Nothing says yet that the login is right, so one connection tries it alone.
    on_trial: bool,
    /// The login was refused, and no connection has signed in since.
    refused: bool,
    locked_until: Option<Instant>,
}

impl LoginGate {
    /// The gate of `server`; without `credentials` there is no login to try.
    pub(crate) fn new(server: String, credentials: bool, notice: Option<LoginNotice>) -> Self {
        Self {
            server,
            notice,
            lock_for: LOGIN_LOCK,
            state: StdMutex::new(State {
                signed_in: 0,
                on_trial: credentials,
                refused: false,
                locked_until: None,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The refusal a request is answered with while the server is locked.
    pub(super) fn locked(&self) -> Option<LoginRefused> {
        let left = self
            .state()
            .locked_until?
            .checked_duration_since(Instant::now())?;
        (!left.is_zero()).then(|| self.refusal(left))
    }

    /// Whether one more connection may be opened beside `connecting` others.
    pub(super) fn may_connect(&self, connecting: usize) -> bool {
        connecting == 0 || !self.state().on_trial
    }

    /// A connection was opened and the login taken; it counts until the answer is dropped.
    pub(super) fn signed_in(self: &Arc<Self>) -> SignedIn {
        let mut state = self.state();
        state.signed_in += 1;
        state.on_trial = false;
        state.refused = false;
        state.locked_until = None;
        SignedIn(Arc::clone(self))
    }

    /// Why a connection could not be opened. A refused login locks the server and comes back as
    /// a [`LoginRefused`]; any other error comes back as it is and says nothing about the login.
    ///
    /// A refusal while another connection is signed in is not about the login either: it is
    /// right, and the provider words its connection limit this way.
    pub(super) fn connect_failed(&self, error: anyhow::Error) -> anyhow::Error {
        let first = {
            let mut state = self.state();
            if state.signed_in > 0
                || !nntp_status(&error).is_some_and(crate::NntpStatusError::refuses_login)
            {
                // The others need not wait for one that is not answered.
                state.on_trial = false;
                return error;
            }
            state.on_trial = true;
            state.locked_until = Some(Instant::now() + self.lock_for);
            !std::mem::replace(&mut state.refused, true)
        };
        // Once for as long as it stays refused, not once per lock.
        if first {
            self.announce();
        }
        self.refusal(self.lock_for).into()
    }

    fn refusal(&self, retry_after: Duration) -> LoginRefused {
        LoginRefused {
            server: self.server.clone(),
            retry_after,
        }
    }

    fn announce(&self) {
        tracing::warn!(
            server = %self.server,
            seconds = self.lock_for.as_secs(),
            "the Usenet server refused the login; it is not asked for a while"
        );
        if let Some(notice) = &self.notice {
            notice
                .database
                .announce_refused_usenet_login(notice.id, &self.server);
        }
    }
}

/// A signed-in connection, for as long as it is open.
pub(super) struct SignedIn(Arc<LoginGate>);

impl Drop for SignedIn {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.signed_in = state.signed_in.saturating_sub(1);
    }
}

/// The gates a runner keeps while it replaces its pools.
#[derive(Default)]
pub(crate) struct Logins(StdMutex<HashMap<UsenetServerId, (String, Arc<LoginGate>)>>);

impl Logins {
    /// The gate of the server `stored` describes: the one it had, unless its address or its
    /// login changed. The password is compared by its reference, which every password entered
    /// has a new one of, so entering the same one again tries it at once too.
    pub(crate) fn gate(
        &self,
        database: &Database,
        stored: &rd_db::UsenetConnectionConfig,
    ) -> Arc<LoginGate> {
        let server = &stored.server;
        let login = format!(
            "{}|{}|{}|{}|{}|{}",
            server.name,
            server.host,
            server.port,
            server.tls,
            server.username.as_deref().unwrap_or_default(),
            stored.password_ref.as_deref().unwrap_or_default(),
        );
        let mut gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, gate)) = gates.get(&server.id)
            && *known == login
        {
            return Arc::clone(gate);
        }
        let gate = Arc::new(LoginGate::new(
            server.name.clone(),
            server.username.is_some(),
            Some(LoginNotice {
                database: database.clone(),
                id: server.id,
            }),
        ));
        gates.insert(server.id, (login, Arc::clone(&gate)));
        gate
    }
}

#[cfg(test)]
impl super::NntpPool {
    /// Every server's lock ends after `lock`, so a test need not wait for minutes; only before
    /// the pool is shared.
    pub(crate) fn with_login_lock(mut self, lock: Duration) -> Self {
        let servers = Arc::get_mut(&mut self.servers).expect("a pool not yet shared");
        for server in servers {
            Arc::get_mut(&mut server.login)
                .expect("a gate not yet shared")
                .lock_for = lock;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use super::{LoginGate, LoginRefused};
    use crate::NntpStatusError;

    fn refusal() -> anyhow::Error {
        NntpStatusError::new(481, "481 Authentication failed")
            .at_login()
            .into()
    }

    #[test]
    fn one_connection_tries_a_login_nobody_has_proven() {
        let gate = Arc::new(LoginGate::new("Main".to_owned(), true, None));
        assert!(gate.may_connect(0) && !gate.may_connect(1));
        let open = gate.signed_in();
        assert!(gate.may_connect(1));

        // Beside a signed-in connection a refusal is the provider's limit.
        assert!(!gate.connect_failed(refusal()).is::<LoginRefused>());
        assert!(gate.locked().is_none() && gate.may_connect(1));

        drop(open);
        assert!(gate.connect_failed(refusal()).is::<LoginRefused>());
        let locked = gate.locked().expect("locked");
        assert!(locked.retry_after > Duration::ZERO && locked.server == "Main");
        assert!(!gate.may_connect(1), "all of them would try once it ends");

        let _open = gate.signed_in();
        assert!(gate.locked().is_none() && gate.may_connect(1));
    }

    #[test]
    fn a_server_that_is_down_or_asks_for_no_login_is_not_locked() {
        let gate = LoginGate::new("Main".to_owned(), true, None);
        gate.connect_failed(anyhow::anyhow!("connection refused"));
        assert!(gate.locked().is_none() && gate.may_connect(1));
        assert!(LoginGate::new("Open".to_owned(), false, None).may_connect(1));
    }
}
