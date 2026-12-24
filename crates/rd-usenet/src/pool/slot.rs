//! Places on a server's lines: choosing, opening and retiring the connections a request runs
//! on, and the guards that give a place or a pending connection back.

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use anyhow::Result;

use super::{ServerPool, line::Line};
use crate::{NntpClient, connections::FileGauge};

/// How long a line may rest between two requests and still be used (RD-1650-17).
///
/// The pool outlives a file, so its lines lie idle until the next one starts. A news server
/// closes such a connection when it sees fit, and not always so that this side hears of it;
/// opening one costs far less than a request that finds out.
pub(super) const IDLE_LIMIT: Duration = Duration::from_secs(60);

#[cfg(test)]
impl super::NntpPool {
    /// Every server's connect deadline set to `deadline`, so a test waits out a silent server
    /// in milliseconds; only before the pool is shared.
    pub(crate) fn with_connect_timeout(mut self, deadline: Duration) -> Self {
        let servers = Arc::get_mut(&mut self.servers).expect("a pool not yet shared");
        for server in servers {
            server.connect_timeout = deadline;
        }
        self
    }

    /// Every server's lines rest for `limit` instead of [`IDLE_LIMIT`]; only before the pool
    /// is shared.
    pub(crate) fn with_idle_limit(mut self, limit: Duration) -> Self {
        let servers = Arc::get_mut(&mut self.servers).expect("a pool not yet shared");
        for server in servers {
            server.idle_limit = limit;
        }
        self
    }
}

impl ServerPool {
    /// A line with room for one more request, opened if need be.
    ///
    /// An idle line is taken first, then a new one while the limit allows, then the least
    /// loaded one: connections are what a provider meters, so every allowed connection is
    /// put to work before any of them carries a second request. With `alone`, a line is
    /// never shared: the caller waits for one of its own, and holds it reserved so nobody
    /// joins it while the request runs.
    ///
    /// The place on a line is taken under the same lock that chose it. Taken afterwards,
    /// two callers could choose the same idle line and both believe they had it alone -
    /// which is what a refusal's confirmation read exists to rule out. `file` is the running
    /// file the request is for, whose connections are counted (RD-1270-21).
    ///
    /// While the server refuses the login the answer is a
    /// [`LoginRefused`](super::login::LoginRefused), at once (RD-1650-17).
    pub(super) async fn slot(
        &self,
        alone: bool,
        file: Option<&Arc<FileGauge>>,
    ) -> Result<Slot<'_>> {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let choice = {
                let mut lines = self.lines.lock().await;
                lines.retain(|line| !line.broken.load(Ordering::Acquire));
                // Before the room is counted: a line that rested too long leaves its place.
                let idle = self.idle_line(&mut lines).await;
                if idle.is_none()
                    && let Some(refused) = self.login.locked()
                {
                    return Err(refused.into());
                }
                let connecting = self.connecting.load(Ordering::Acquire);
                let room = lines.len().saturating_add(connecting) < self.connections
                    && self.login.may_connect(connecting);
                let depth = self.depth.load(Ordering::Acquire);
                let open = |line: &&Arc<Line>| !line.reserved.load(Ordering::Acquire);
                match (idle, room) {
                    (Some(line), _) => Choice::Use(self.take(&line, alone, file)),
                    // Reserved under the lock, so two callers cannot both see the same room.
                    (None, true) => Choice::Connect(Connecting::reserve(self)),
                    (None, false) if alone => Choice::Wait,
                    (None, false) => lines
                        .iter()
                        .filter(open)
                        .filter(|line| line.in_flight.load(Ordering::Acquire) < depth)
                        .min_by_key(|line| line.in_flight.load(Ordering::Acquire))
                        .map_or(Choice::Wait, |line| {
                            Choice::Use(self.take(line, false, file))
                        }),
                }
            };
            match choice {
                Choice::Use(slot) => return Ok(slot),
                Choice::Connect(reservation) => {
                    // Bounded (RD-1560-18): a server that accepts and stays silent ends here
                    // as an error the caller counts as a fault, the reservation released.
                    let client = NntpClient::connect_within(&self.config, self.connect_timeout)
                        .await
                        .map_err(|error| self.login.connect_failed(error))?;
                    let line = Arc::new(Line::new(client, self.login.signed_in()));
                    // Taken before the line is visible to anyone else.
                    let slot = self.take(&line, alone, file);
                    self.lines.lock().await.push(line);
                    drop(reservation);
                    return Ok(slot);
                }
                Choice::Wait => notified.await,
            }
        }
    }

    /// An idle line that can take a request. Those found on the way that rested too long, or
    /// that the server has closed, are dropped from `lines`, which closes them and makes room
    /// for a new one: they cost no request an attempt (RD-1650-17).
    async fn idle_line(&self, lines: &mut Vec<Arc<Line>>) -> Option<Arc<Line>> {
        loop {
            let at = lines.iter().position(|line| {
                !line.reserved.load(Ordering::Acquire)
                    && line.in_flight.load(Ordering::Acquire) == 0
            })?;
            if lines[at].is_fresh(self.idle_limit).await {
                return Some(Arc::clone(&lines[at]));
            }
            lines.remove(at);
        }
    }

    /// One place on `line`, counted at once; `exclusive` keeps everyone else off it. The
    /// line counts as busy for its server from its first request, and for `file` from the
    /// first of that file's.
    fn take(&self, line: &Arc<Line>, exclusive: bool, file: Option<&Arc<FileGauge>>) -> Slot<'_> {
        let first = line.in_flight.fetch_add(1, Ordering::AcqRel) == 0;
        if first && let Some(gauge) = &self.gauge {
            gauge.line_busy();
        }
        if exclusive {
            line.reserved.store(true, Ordering::Release);
        }
        if let Some(file) = file {
            line.files.enter(file);
        }
        Slot {
            pool: self,
            line: Arc::clone(line),
            after_rest: first && line.is_used(),
            exclusive,
            file: file.cloned(),
        }
    }

    /// Drops a line that is no longer in step; whatever it still owes its callers is lost.
    pub(super) async fn retire(&self, line: &Arc<Line>) {
        line.broken.store(true, Ordering::Release);
        self.lines
            .lock()
            .await
            .retain(|open| !Arc::ptr_eq(open, line));
        self.changed.notify_waiters();
    }
}

enum Choice<'a> {
    Use(Slot<'a>),
    Connect(Connecting<'a>),
    Wait,
}

/// A reserved place for a connection that is still being opened.
///
/// Released on drop - after the line is in the pool, after a failed connect, and when the
/// caller's future is dropped mid-handshake, which a shutdown does. Without the guard a
/// cancelled connect would keep counting against the limit for the pool's lifetime, and at
/// one connection per server every later caller would wait forever.
struct Connecting<'a> {
    pool: &'a ServerPool,
}

impl<'a> Connecting<'a> {
    fn reserve(pool: &'a ServerPool) -> Self {
        pool.connecting.fetch_add(1, Ordering::AcqRel);
        Self { pool }
    }
}

impl Drop for Connecting<'_> {
    fn drop(&mut self) {
        self.pool.connecting.fetch_sub(1, Ordering::AcqRel);
        self.pool.changed.notify_waiters();
    }
}

/// One request's place on a line; releases it on drop, however the request ended.
pub(super) struct Slot<'a> {
    pool: &'a ServerPool,
    pub(super) line: Arc<Line>,
    /// The line had carried requests and was idle when this one took it.
    pub(super) after_rest: bool,
    exclusive: bool,
    file: Option<Arc<FileGauge>>,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if self.exclusive {
            self.line.reserved.store(false, Ordering::Release);
        }
        if let Some(file) = &self.file {
            self.line.files.leave(file);
        }
        self.line.note_leaving();
        if self.line.in_flight.fetch_sub(1, Ordering::AcqRel) == 1
            && let Some(gauge) = &self.pool.gauge
        {
            gauge.line_idle();
        }
        self.pool.changed.notify_waiters();
    }
}
