//! Whether a server keeps the answers to pipelined commands in step, and what is remembered of
//! one that does not (RD-108-27).

use std::{
    collections::HashSet,
    sync::{LazyLock, atomic::Ordering},
};

use super::{PIPELINE_DEPTH, ServerPool, line::Named};
use crate::NntpServerConfig;

/// Servers whose answers were found out of step under pipelining, by `host:port`.
///
/// A pool lives for one file; without this, every file would probe the same server again,
/// lose a line and two articles to the probe and log the same warning. Process-wide on
/// purpose and forgotten at restart: a provider that fixes its frontend gets pipelining back
/// with the next start, not with a reinstall.
static OUT_OF_STEP: LazyLock<std::sync::Mutex<HashSet<String>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashSet::new()));

/// Commands a line to this server may carry at once when a pool is built.
pub(super) fn starting_depth(config: &NntpServerConfig) -> usize {
    if out_of_step().contains(&endpoint(config)) {
        1
    } else {
        PIPELINE_DEPTH
    }
}

impl ServerPool {
    /// What the `222` line named, and what that says about pipelining on this server.
    pub(super) fn note_naming(&self, named: &Named, message_id: &str) {
        match named {
            Named::Requested => {}
            Named::Nothing => {
                self.keep_in_step("the server names no message-id on its 222 line");
            }
            Named::Other(answered) => self.keep_in_step(&format!(
                "its 222 line named {answered} for {message_id}, an id nobody asked for"
            )),
        }
    }

    /// One command per connection from now on, for this server, for the rest of the process.
    ///
    /// The wire behaviour before RD-108-25, which the field showed this server to be fine
    /// with. Logged once per process, at the moment the pipelining is given up.
    pub(super) fn keep_in_step(&self, reason: &str) {
        if self.depth.swap(1, Ordering::AcqRel) == 1 {
            return;
        }
        out_of_step().insert(endpoint(&self.config));
        tracing::warn!(
            host = %self.config.host,
            reason,
            "NNTP pipelining given up for this server; one command per connection from now on"
        );
        self.changed.notify_waiters();
    }
}

fn endpoint(config: &NntpServerConfig) -> String {
    format!("{}:{}", config.host, config.port)
}

fn out_of_step() -> std::sync::MutexGuard<'static, HashSet<String>> {
    match OUT_OF_STEP.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
