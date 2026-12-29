//! Removing replaced plugin versions without being asked (RD-1750-04), while
//! `plugin_superseded_auto_remove` is on, which it is by default.
//!
//! This module only picks; `plugin_handlers::remove_among`, the removal by hand, decides. So what
//! runs, what the next start loads, what is under test and what unfinished work is bound to stays
//! here for the same reasons and by the same code. What is picked is narrower than what a person
//! may take:
//!
//! - only versions **older** than the one that runs. A newer one that does not run was put aside
//!   on purpose -- rolled back from, or an update waiting for its test -- and an automatic update
//!   would only fetch and activate it again.
//! - only versions this start loaded. One that was installed since is waiting for a decision or
//!   for the next start; that also keeps every running install out of reach.
//! - no withdrawn version: like the start's sweep, this deletes nothing somebody has to look at.
//! - not the one that ran before, and not the newest of the older ones, until the version that
//!   runs has answered a real call without an error ([`worked`]). Usually those are the same one;
//!   the recorded predecessor is missing or old after an update that came by hand or with the
//!   program, and then only the second is right.
//!
//! The proof is the plugin's execution history, which is in the database: a call before a restart
//! counts after it, and so does one made while the version was under test. The history keeps the
//! newest 50 calls per plugin; a proof that fell out of it before a look leaves the version where
//! it is until the next one.

use std::{collections::HashSet, time::Duration};

use crate::{
    ApiError, AppState,
    audit::{Actor, AuditContext},
    plugin_handlers::{PluginVersionEntry, remove_among},
    plugin_lifecycle::{lifecycles, loadable_versions, loaded_at_start},
};

/// How long a start runs before the first look: an update takes effect at a start, and by then
/// the queue has picked up what was waiting.
const START_DELAY: Duration = Duration::from_secs(15 * 60);
/// How long the service waits between two looks. A look reads the manifests and a few rows.
const INTERVAL: Duration = Duration::from_secs(60 * 60);
/// The `source` in the audit record; the removal by hand writes `superseded`.
const SOURCE: &str = "superseded_automatic";
/// The outcome the execution history files for a call that returned a result.
const SUCCEEDED: &str = "ok";
/// Calls that only ask a plugin what it is for. Every pasted address asks every crawler, so an
/// answer to one of these says that the component loads and not that it does its work.
const QUESTIONS: [&str; 4] = ["claims_url", "claims", "cache_kinds", "sets"];

/// Starts the loop, which ends with the stop.
pub fn start(state: &AppState) {
    let state = state.clone();
    let shutdown = state.runtime.shutdown.clone();
    rd_api_core::background::periodic(
        "plugin_auto_removal",
        START_DELAY,
        INTERVAL,
        shutdown,
        move || pass(state.clone()),
    );
}

async fn pass(state: AppState) {
    if let Err(error) = look(&state).await {
        tracing::warn!(
            code = error.code(),
            reason = error.message(),
            "replaced plugin versions could not be looked at"
        );
    }
}

/// One look: removes what may go now and answers what went. Nothing while the setting is off.
pub async fn look(state: &AppState) -> Result<Vec<PluginVersionEntry>, ApiError> {
    if !crate::settings_store::read_settings(state)
        .await?
        .plugin_superseded_auto_remove
    {
        return Ok(Vec::new());
    }
    // Held over both halves, so that nobody chooses a version between the picking and the removal.
    let _turn = state.admin.plugin_versions_turn.take().await;
    let picked = pick(state).await?;
    if picked.is_empty() {
        return Ok(Vec::new());
    }
    let audit = AuditContext {
        actor: Actor::system(),
        trace: None,
    };
    let outcome = remove_among(state, &audit, SOURCE, |manifest| {
        picked.contains(&(manifest.id.to_string(), manifest.version.clone()))
    })
    .await?;
    if !outcome.removed.is_empty() {
        tracing::info!(
            count = outcome.removed.len(),
            versions = %names(&outcome.removed),
            "removed replaced plugin versions"
        );
    }
    // A version that is still needed is no news; one that could not be deleted is.
    for kept in outcome
        .kept
        .iter()
        .filter(|kept| kept.reason.code == "plugin.remove_failed")
    {
        tracing::warn!(
            plugin = %kept.name,
            version = %kept.version,
            reason = %kept.reason.message,
            "a replaced plugin version could not be removed"
        );
    }
    Ok(outcome.removed)
}

fn names(versions: &[PluginVersionEntry]) -> String {
    versions
        .iter()
        .map(|entry| format!("{} {}", entry.name, entry.version))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The `(plugin id, version)` pairs the removal may be asked for.
async fn pick(state: &AppState) -> Result<HashSet<(String, String)>, ApiError> {
    let mut picked = HashSet::new();
    // Without a record of what this start loaded nothing says which versions are leftovers.
    let Some(started) = state.admin.plugins.started_versions() else {
        return Ok(picked);
    };
    let versions = loadable_versions(state).await?;
    for entry in lifecycles(state, &versions).await? {
        let (Some(running), Some(installed)) =
            (&entry.running_version, versions.get(&entry.plugin_id))
        else {
            continue;
        };
        let older = older_than(
            running,
            loaded_at_start(Some(&started), &entry.plugin_id, installed),
        );
        if older.is_empty() {
            continue;
        }
        let worked = worked(state, &entry.plugin_id, running).await?;
        picked.extend(
            replaceable(older, entry.previous_version.as_deref(), worked)
                .into_iter()
                .map(|version| (entry.plugin_id.clone(), version)),
        );
    }
    Ok(picked)
}

fn older_than(running: &str, mut versions: Vec<String>) -> Vec<String> {
    versions.retain(|version| rd_plugin_host::compare_versions(version, running).is_lt());
    versions
}

/// The versions of `older` that need not wait for the one that runs to work: all of them once it
/// has, and until then all but the one that ran before it and the newest.
fn replaceable(older: Vec<String>, previous: Option<&str>, worked: bool) -> Vec<String> {
    if worked {
        return older;
    }
    let newest = older
        .iter()
        .max_by(|left, right| rd_plugin_host::compare_versions(left, right))
        .cloned();
    older
        .into_iter()
        .filter(|version| Some(version) != newest.as_ref() && Some(version.as_str()) != previous)
        .collect()
}

/// Whether this version of the plugin has answered a real call without an error.
async fn worked(state: &AppState, id: &str, version: &str) -> Result<bool, ApiError> {
    Ok(state
        .database
        .plugin_executions(id, rd_db::MAX_EXECUTIONS_PER_PLUGIN)
        .await?
        .iter()
        .any(|call| {
            call.plugin_version == version
                && call.outcome == SUCCEEDED
                && !QUESTIONS.contains(&call.operation.as_str())
        }))
}

#[cfg(test)]
mod tests {
    use super::{SUCCEEDED, older_than, replaceable};

    fn versions(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_newer_version_and_the_running_one_are_never_picked() {
        assert_eq!(
            older_than("1.9.0", versions(&["1.10.0", "1.9.0", "1.2.0"])),
            versions(&["1.2.0"]),
            "by SemVer, not by text"
        );
    }

    #[test]
    fn until_the_running_version_worked_the_last_replaced_one_stays() {
        let older = versions(&["3.0.0", "2.0.0", "1.0.0"]);
        assert_eq!(
            replaceable(older.clone(), Some("3.0.0"), false),
            versions(&["2.0.0", "1.0.0"])
        );
        assert_eq!(
            replaceable(older.clone(), None, false),
            versions(&["2.0.0", "1.0.0"]),
            "without a record of what ran before, the newest"
        );
        assert_eq!(
            replaceable(older.clone(), Some("1.0.0"), false),
            versions(&["2.0.0"]),
            "a recorded predecessor and the newest, whichever of them is right"
        );
        assert_eq!(replaceable(older.clone(), Some("3.0.0"), true), older);
    }

    #[test]
    fn success_is_what_the_execution_history_calls_it() {
        assert_eq!(rd_plugin_host::ExecutionOutcome::Ok.as_str(), SUCCEEDED);
    }
}
