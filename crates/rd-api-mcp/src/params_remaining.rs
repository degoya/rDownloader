//! Parameters for the tools RD-120-55 added: the thirteen capabilities RD-120-32 left
//! unclassified, checked against the owner's line and taken in where none of its four marks
//! applies.
//!
//! Same arrangement as [`super::params_handling`]: string-typed mirrors of the REST query
//! strings and bodies, turned into the REST type by [`super::params_handling::body`] so that the
//! REST type itself deserialises them and the handler answers with its own codes. [`object`]
//! leaves an absent argument out rather than sending `null`, because several of the query types
//! default a missing field and would refuse a `null` one.

use rmcp::schemars;
use serde::{Deserialize, Serialize};

/// A JSON object from the arguments that were given; an absent one is left out, not `null`.
pub(crate) fn object(pairs: &[(&str, serde_json::Value)]) -> serde_json::Value {
    serde_json::Value::Object(
        pairs
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect(),
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct PluginMessagesParams {
    /// A two-letter language tag: `de`, `en`, `es` or `fr`.
    pub locale: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct AutomationRunsParams {
    /// Only the runs of this automation (id from list_automations).
    #[serde(default)]
    pub automation_id: Option<String>,
    /// Newest runs to return (1-500).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Resetting an automation's version history (RD-1280-01), with the question every tool that
/// empties a store asks first (`crate::confirm`).
#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ResetAutomationVersionsParams {
    /// The automation (id from list_automations).
    pub id: String,
    /// `true` together with `confirmation`; without it the call asks again.
    #[serde(default)]
    pub confirmed: bool,
    /// The code from this tool's own question, once the person agreed. Without it the call
    /// changes nothing and answers with the question.
    #[serde(default)]
    pub confirmation: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct DryRunParams {
    /// The trigger to simulate, as get_automation_vocabulary lists it, e.g. `package_completed`.
    pub trigger: String,
    /// A package (id from list_packages) to judge the conditions against. Absent evaluates
    /// against nothing, which only a condition-free automation matches.
    #[serde(default)]
    pub package_id: Option<String>,
    /// An automation that need not be saved or switched on, to judge on its own: `trigger`,
    /// `condition`, and optionally `schedule` and `actions` as create_automation takes them,
    /// and `automation_id` when it is an edit of a saved one. Absent judges every enabled
    /// automation.
    #[serde(default)]
    pub draft: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct DeliveriesParams {
    /// Newest deliveries to return (1-500).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct SubscriptionItemsParams {
    /// The subscription, as list_subscriptions reports it.
    pub id: String,
    /// `pending` (default), `queued`, `dismissed`, `skipped` or `all`.
    #[serde(default)]
    pub state: Option<String>,
    /// Rows per page.
    #[serde(default)]
    pub limit: Option<i64>,
    /// Rows to skip, for the next page.
    #[serde(default)]
    pub offset: Option<i64>,
    /// Only items found at or before this RFC 3339 moment: the newest_discovered_at an earlier
    /// read reported, so later pages hold no hit found since that read.
    #[serde(default)]
    pub until: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct SubscriptionRunsParams {
    /// The subscription, as list_subscriptions reports it.
    pub id: String,
    /// Newest runs to return.
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct SubscriptionSwitchParams {
    /// The subscription, as list_subscriptions reports it.
    pub id: String,
    pub enabled: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ReviewParams {
    /// The item, as list_subscription_items reports it.
    pub id: String,
    /// `queued` hands the hit to the LinkGrabber; `dismissed` sets it aside.
    pub state: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct PendingReviewParams {
    /// The subscription, as list_subscriptions reports it.
    pub id: String,
    /// `queued` hands the hits to the LinkGrabber; `dismissed` sets them aside.
    pub state: String,
    /// Only these of its pending items, as list_subscription_items reports them.
    #[serde(default)]
    pub item_ids: Option<Vec<String>>,
    /// Only items found at or before this RFC 3339 moment: the newest_discovered_at that
    /// list_subscription_items reported, so hits found after that read stay pending.
    #[serde(default)]
    pub until: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct RequeueParams {
    /// The subscription, as list_subscriptions reports it.
    pub id: String,
    /// Its items to queue again, as list_subscription_items reports them (1-200).
    pub item_ids: Vec<String>,
    /// Queue an item whose address is still in the LinkGrabber or the download list anyway.
    #[serde(default)]
    pub allow_duplicate: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct StreamRunsParams {
    /// Only the occurrences of this schedule (id from list_stream_schedules).
    #[serde(default)]
    pub schedule_id: Option<String>,
    /// Newest occurrences to return (1-200).
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct RecordNowParams {
    /// The livestream's address.
    pub url: String,
    /// The package name; the address's own when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// A quality selector such as `best` or `720p`.
    #[serde(default)]
    pub quality: Option<String>,
    /// The category (id from list_configuration section categories).
    #[serde(default)]
    pub category_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct PluginUpdateSettingsParams {
    /// On: every installed plugin, and every plugin installed later, installs its updates by
    /// itself. Off: each plugin's own policy applies again, unchanged.
    pub automatic_updates: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct TestRegexParams {
    /// The regular expression, as a routing rule would carry it.
    pub pattern: String,
    /// Up to 50 sample texts, each at most 512 bytes, to match it against.
    pub samples: Vec<String>,
    /// Replaces every match (`$1`, `${name}` name groups), as a package-name regex rule does;
    /// each sample's result then carries `replaced`.
    pub replacement: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct UpdateCaptureAgentSettingsParams {
    /// `true` pauses the desktop agent's clipboard watching, `false` resumes it; left out, it
    /// stays as it is. Click'n'Load, the browser extension and rdownloader:// links are not
    /// affected, and what is copied while paused is never delivered later.
    #[serde(default)]
    pub clipboard_paused: Option<bool>,
    /// Shortcuts to change, by command (open, start_all, pause_all, pause_half_hour, pause_hour,
    /// clipboard_watch, send_clipboard, game_mode, install_server_update, auto_install, quit,
    /// add_all_from_linkgrabber, add_all_from_linkgrabber_paused, install_update, restart_server,
    /// about, link, autostart, send_clipboard_enqueue): a combination such as "CmdOrCtrl+Alt+V",
    /// or `null` for none.
    /// Commands left out keep theirs.
    #[serde(default)]
    pub shortcuts: Option<std::collections::BTreeMap<String, Option<String>>>,
    /// Replaces the game mode as a whole: `enabled` (the switch, on when left out), `full_screen`
    /// (Windows), `processes` (names such as "game.exe"), `action` (`pause` or `profile`) and
    /// `profile_id` for `profile`. Left out, it stays as it is.
    #[serde(default)]
    pub game_mode: Option<GameModeParams>,
}

/// The agent's game mode (RD-1240-19), as a whole.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
pub(crate) struct GameModeParams {
    /// Switched on (default) or off, like the tray's "Pause while gaming"; off keeps the
    /// programs and full screen for the next time and lifts the agent's running pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Step aside while a full-screen program is in front (Windows only).
    #[serde(default)]
    pub full_screen: bool,
    /// Process names to step aside for, such as "game.exe"; compared without case and ending.
    #[serde(default)]
    pub processes: Vec<String>,
    /// `pause` (default): pause the queue; `profile`: switch on the profile in `profile_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// The bandwidth profile for `action: profile`.
    #[serde(default)]
    pub profile_id: Option<String>,
}
