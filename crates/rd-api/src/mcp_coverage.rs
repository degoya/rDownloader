//! What the interface can do, what the toolbox can do, and why the difference is the shape it
//! is (RD-120-29).
//!
//! ## Why this table exists at all
//!
//! The question that produced it was not a defect report but a question: *are all functions
//! available over MCP, or are newer ones not covered?* Answering it once would have produced a
//! list, and a list of gaps is stale the moment somebody adds a route. So the answer is a
//! table with a **decision** per capability, and [`tests`] holds it against
//! [`crate::openapi_document`] in both directions: an operation that falls into no capability
//! fails the build, and a capability that matches no operation fails it too. Adding a REST
//! route without saying whether the toolbox should have it is therefore not possible, which is
//! the only way a coverage answer stays true.
//!
//! ## Why the unit is a capability and not a route
//!
//! What a person would name — "the settings document", "remote jobs", "solving captchas" — and a
//! capability counts as covered when the toolbox can *do the thing*, not when every route
//! beneath it has its own tool. `list_batches` has no tool; the LinkGrabber capability it
//! belongs to is covered by collect, check and enqueue. Where one question has several routes —
//! the six read-outs of a torrent's panel — the tool takes a `view` and every route it reaches
//! is listed in `TOOL_ALSO_REACHES`, which [`tools_for`] reads too.
//!
//! ## Everything, unless the owner said no (RD-120-32)
//!
//! RD-120-29 built this table on the premise that a toolbox should do "the right thing" rather
//! than everything, and left forty capabilities out on it — "that is done with the mouse",
//! "a position in a list the caller cannot see". The owner's intent was always the opposite:
//! **whatever a person can do in the interface, an agent can do too.** A list the caller cannot
//! see is an argument for a listing tool, not against the tools that act on its rows.
//!
//! What stays out is of two kinds, and each row says which:
//!
//! * **The owner's decision of 2026-09-23**, one reason for all of its rows, [`OWNER_LINE`]: a
//!   tool that hands out a secret, takes one in, gives a consent, or changes something outside
//!   this machine irreversibly is not offered. Nine rows are his list; three more are the parts
//!   of the thirteen RD-120-55 checked that meet one of the marks. Anybody adding a capability
//!   later checks it against those four marks before writing a tool for it.
//! * **Redundant**: a second spelling of something a tool already does, or not a user-facing
//!   capability at all. The reason names the tool that does it.
//!
//! RD-120-32's specification left thirteen rows unclassified. The owner answered on
//! 2026-09-24 that they come in too, unless one meets a mark (RD-120-55); the rows taken by
//! RD-120-55 are those, and the parts that met a mark sit with the owner's rows.

use axum::http::Method;

/// One route prefix a capability claims, and optionally the single method it claims it for.
///
/// Prefix rather than exact path so that `/api/v1/downloads/{id}/torrent/peers` needs no entry
/// of its own once the torrent panel claims `/api/v1/downloads/{id}/torrent`. The longest
/// prefix wins, and among equal prefixes the one naming a method wins over the one that does
/// not — which is what lets `GET /api/v1/site-rules` be covered while `POST` to the same path
/// is not.
pub(crate) struct Claim {
    pub prefix: &'static str,
    /// `None` claims every method on the prefix.
    ///
    /// Spelled as an uppercase name rather than as an [`Method`]: `Method` owns a `Box` for
    /// its extension case, so it carries drop glue, and a `&[Claim]` nested inside a `const`
    /// item then cannot be promoted to `'static` — `error[E0493]: destructor of [Claim; 1]
    /// cannot be evaluated at compile-time`. `scope_policy`'s flat table does not hit this;
    /// this one is a slice of slices, which does.
    pub method: Option<&'static str>,
}

const fn any(prefix: &'static str) -> Claim {
    Claim {
        prefix,
        method: None,
    }
}

const fn only(prefix: &'static str, method: &'static str) -> Claim {
    Claim {
        prefix,
        method: Some(method),
    }
}

/// Whether the toolbox covers a capability, and if not, why not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Decision {
    /// The toolbox can do this. Which tools is read from [`rd_api_mcp::TOOL_POLICY`], not written
    /// here, so the two cannot drift.
    Covered,
    /// Deliberately out, with the reason. Never empty.
    Omitted(&'static str),
}

/// One thing a person can do with rDownloader.
pub(crate) struct Capability {
    /// In the words the interface uses.
    pub name: &'static str,
    /// Where it lives on screen, or `-` when it has no screen at all.
    pub surface: &'static str,
    pub claims: &'static [Claim],
    pub decision: Decision,
}

const fn covered(
    name: &'static str,
    surface: &'static str,
    claims: &'static [Claim],
) -> Capability {
    Capability {
        name,
        surface,
        claims,
        decision: Decision::Covered,
    }
}

const fn omitted(
    name: &'static str,
    surface: &'static str,
    claims: &'static [Claim],
    why: &'static str,
) -> Capability {
    Capability {
        name,
        surface,
        claims,
        decision: Decision::Omitted(why),
    }
}

/// The one reason the owner gave for the nine capabilities he decided to keep out.
///
/// Written once and referenced by every row it keeps out on purpose: the decision is his, taken
/// over the whole list on 2026-09-23 (in his words: we do not want to offer these, it would be
/// too much), and separately argued sentences would read as subagent judgements somebody could
/// reopen one by one. RD-120-55 applied the same line to the thirteen RD-120-32 left open, so
/// three more rows carry it -- the line, not a derivation of its own.
pub(crate) const OWNER_LINE: &str = "Owner's decision, 2026-09-23 (RD-120-32): not offered. \
     A tool that hands out a secret, takes one in, gives a consent, or changes something \
     outside this machine irreversibly is not offered -- not because it could not be built, \
     but because an agent holding it could do what the person meant to do themselves.";

/// Every capability this installation has, and the decision about each.
///
/// Sorted by nothing in particular: covered first, then the omissions grouped by the part of
/// the product they belong to, because that is the order a reader checks them in.
///
/// **A `static` and not a `const`, and that is load-bearing.** A `const` is inlined at every
/// use site, so `COVERAGE.iter()` here and `COVERAGE.iter()` in a test are free to be two
/// different arrays at two different addresses. [`capability_for`] returns a reference into
/// the table and its callers ask `std::ptr::eq` whether it is *this* capability, which is
/// silently always false when the copies differ -- and the failure is not a wrong answer but
/// an empty one: every capability reads as matching no route at all. A `static` has exactly
/// one address, so identity means what it looks like it means.
pub(crate) static COVERAGE: &[Capability] = &[
    // ---- covered ----
    covered(
        "Queue: add, list and control downloads",
        "Downloads",
        &[
            only("/api/v1/downloads", "GET"),
            only("/api/v1/downloads", "POST"),
            only("/api/v1/downloads/{id}", "GET"),
            any("/api/v1/downloads/bulk"),
            any("/api/v1/downloads/summary"),
        ],
    ),
    covered(
        "Packages in the queue: list, and delete with or without their files on disk (`delete_files`)",
        "Downloads",
        &[
            only("/api/v1/packages", "GET"),
            only("/api/v1/packages/{id}", "GET"),
            any("/api/v1/packages/delete"),
        ],
    ),
    covered(
        "LinkGrabber: collect, check, enqueue",
        "LinkGrabber",
        &[
            any("/api/v1/collector/batches"),
            any("/api/v1/collector/candidates/check"),
            only("/api/v1/collector/packages", "GET"),
            any("/api/v1/collector/packages/enqueue"),
        ],
    ),
    // RD-1100-07: direct unpack is one key of this document (`direct_unpack`, named in
    // update_settings' description) and one field of a category's post-processing
    // (update_category_postprocess); neither has a route of its own.
    // RD-1140-01: `unwrap_package_folder` the same way, plus create/update_category.
    // RD-1190-14: `account_traffic_action` and `account_traffic_overrides` the same way; the
    // accounts held for their traffic are read with get_queue_pause.
    // RD-1410-01: `sequential_packages` (package by package) the same way, named in
    // get_settings' description.
    // RD-1710-03: `replace_slow_connections` the same way, named there too.
    // RD-1420-02: `accept_local_network_names` (the host check's local names) the same way,
    // named with `allowed_hosts` in update_settings' description.
    // RD-1420-03: `refuse_unknown_archive_tool_version` the same way, named in update_settings'
    // description.
    // RD-1480-11: `notification_language` the same way, named in list_notification_rules'
    // description.
    // RD-1620-15: `torrent_local_trackers_allowed` the same way, named in update_settings' and
    // update_torrent_trackers' descriptions.
    // RD-1540-03: `multihoster_host_order` (the order per hoster) the same way, named in
    // get_settings' description.
    // RD-1640-02: `check_links_at_hoster` the same way, named there and in check_links'
    // description.
    // RD-1730-04: `click_and_load_autostart` the same way, named in get_settings' description.
    covered(
        "The settings document",
        "Settings",
        &[any("/api/v1/settings")],
    ),
    // RD-1180-01, RD-1180-03, RD-1240-19: a row of its own beside the document, which the tray
    // switches too.
    covered(
        "The desktop agent's clipboard pause, shortcuts and game mode",
        "Settings > Clients & API > Desktop",
        &[any("/api/v1/settings/capture-agent")],
    ),
    covered(
        "Full backup: schedule, runs and history",
        "Settings > Backup",
        &[
            only("/api/v1/backups", "GET"),
            only("/api/v1/backups", "PUT"),
            any("/api/v1/backups/runs"),
        ],
    ),
    // RD-160-02: no destination carries a secret (a profile by id, an rclone remote by name),
    // so the whole of it is offered.
    covered(
        "Full backup: destinations, retention and verification",
        "Settings > Backup",
        &[
            any("/api/v1/backups/destinations"),
            any("/api/v1/backups/archives"),
            any("/api/v1/backups/verifications"),
        ],
    ),
    // RD-1260-03: `selectable`, whether the hand pickers offer a category, is a field of the
    // category body, named in create/update_category's descriptions.
    covered(
        "Categories, and whether the pickers offer one",
        "Settings > Routing",
        &[any("/api/v1/categories"), any("/api/v1/categories/{id}")],
    ),
    covered(
        "Routing rules",
        "Settings > Routing",
        &[
            any("/api/v1/category-rules"),
            any("/api/v1/category-rules/{id}"),
        ],
    ),
    covered(
        "Storage roots",
        "Settings > Storage",
        &[any("/api/v1/storage-roots")],
    ),
    covered(
        "Watched folders",
        "Settings > Intake",
        &[any("/api/v1/hotfolders")],
    ),
    omitted(
        "A path that works for a new watched folder",
        "Settings > Intake",
        &[any("/api/v1/hotfolders/example")],
        "Fills in the form of a new watched folder. create_hotfolder needs no such step: a path \
         that does not work is refused with one that does.",
    ),
    covered(
        "Provider accounts",
        "Settings > Accounts",
        &[any("/api/v1/accounts"), any("/api/v1/accounts/{id}")],
    ),
    covered(
        "Order of the accounts (which multihoster gets a hoster's links first)",
        "Settings > Accounts",
        &[any("/api/v1/accounts/order")],
    ),
    // ---- RD-1590-01 ----
    covered(
        "Previewing the accounts of another program's account file",
        "Settings > Accounts > Import accounts",
        &[any("/api/v1/accounts/import/preview")],
    ),
    omitted(
        "Taking over the accounts of another program's account file",
        "Settings > Accounts > Import accounts",
        &[any("/api/v1/accounts/import")],
        "Owner's decision, 2026-12-15 (RD-1590-01): the preview only. The take-over runs in the \
         interface alone, so the file with the passwords never passes through a model; the \
         preview answers without any of them.",
    ),
    covered(
        "The provider table",
        "Settings > Accounts",
        &[any("/api/v1/providers")],
    ),
    covered(
        "Proxy profiles",
        "Settings > Network",
        &[any("/api/v1/proxy-profiles")],
    ),
    covered(
        "Usenet servers",
        "Settings > Usenet",
        &[
            any("/api/v1/usenet/servers"),
            any("/api/v1/usenet/servers/{id}"),
        ],
    ),
    // RD-1590-02: what a SABnzbd or NZBGet configuration would bring over, without passwords.
    covered(
        "Preview of Usenet servers to import from SABnzbd or NZBGet",
        "Settings > Usenet > Import servers",
        &[any("/api/v1/usenet/server-import/preview")],
    ),
    omitted(
        "Importing Usenet servers from SABnzbd or NZBGet",
        "Settings > Usenet > Import servers",
        &[any("/api/v1/usenet/server-import")],
        "Owner's decision, 2026-12-15 (RD-1590-02): preview only. The file carries the \
         servers' passwords; the takeover happens in the interface, so such a file never has \
         to go through a model to be used.",
    ),
    // RD-1590-04: categories hold no secret, so the takeover is a tool as well (owner,
    // 2026-12-15); the descriptions ask for the file without its server section.
    covered(
        "Categories taken over from SABnzbd or NZBGet",
        "Settings > Routing > Categories > Import categories",
        &[any("/api/v1/category-import")],
    ),
    covered(
        "A category's default priority",
        "Settings > Routing > category editor",
        &[any("/api/v1/categories/{id}/default-priority")],
    ),
    covered(
        "Notification targets and rules",
        "Settings > Notifications",
        &[
            any("/api/v1/notifications/targets"),
            any("/api/v1/notifications/targets/{id}"),
            any("/api/v1/notifications/rules"),
            // RD-1280-02: the placeholders a rule's own title and text may name; RD-1290-02 adds
            // the traffic budget's, named by list_notification_placeholders' description.
            // RD-1290-04: the queue's moments are events create_notification_rule names.
            any("/api/v1/notifications/placeholders"),
        ],
    ),
    // RD-1240-13: the browsers a `web_push` destination sends to; a lost device is removed here.
    covered(
        "Browsers that receive push messages",
        "Settings > Interface",
        &[
            only("/api/v1/notifications/web-push/subscriptions", "GET"),
            any("/api/v1/notifications/web-push/subscriptions/{id}"),
        ],
    ),
    omitted(
        "Turning push on in this browser",
        "Settings > Interface",
        &[
            only("/api/v1/notifications/web-push/subscriptions", "POST"),
            any("/api/v1/notifications/web-push/key"),
        ],
        "A push subscription is made by a browser's own push service for that very browser; an \
         agent has no browser to subscribe. list_web_push_subscriptions and \
         delete_web_push_subscription manage the ones there are.",
    ),
    covered(
        "Subscriptions",
        "Subscriptions",
        &[
            any("/api/v1/subscriptions"),
            any("/api/v1/subscriptions/{id}"),
        ],
    ),
    covered(
        "Livestream channels",
        "Streams",
        &[any("/api/v1/streams/channels")],
    ),
    covered(
        "Automations",
        "Automation",
        &[
            any("/api/v1/automations"),
            any("/api/v1/automations/{id}"),
            any("/api/v1/automations/{id}/enable"),
        ],
    ),
    // RD-120-28 found the reason this one reads through the route rather than the manifests:
    // a tool answering from a manifest alone cannot see the execution store, so it reported
    // `active: false` for every plugin and would have reported `execution_count: 0` for one
    // that had run a thousand times. The decision was not to patch the field but to stop
    // having a second implementation -- see `tools_config`'s plugins section.
    // Removing every superseded version at once (RD-1140-04) is the same uninstall, many times;
    // `remove_superseded_plugin_versions` reaches both routes, `/{id}/superseded` through the
    // `{id}` prefix. RD-1750-04: the service's own removal is the setting
    // `plugin_superseded_auto_remove`, named in update_settings' and that tool's description.
    covered(
        "Installed plugins: switch and uninstall",
        "Settings > Plugins",
        &[
            only("/api/v1/plugins", "GET"),
            any("/api/v1/plugins/{id}"),
            any("/api/v1/plugins/superseded"),
        ],
    ),
    // RD-160-05. Not the trust decision "Plugin trust and installation" keeps out: the packages
    // are the release's own, signed with the key the binary carries, so installing one confirms
    // no key and admits nobody else's code. It is the same act as switching a shipped plugin
    // on, which `set_plugin_enabled` already does. Removing a service (RD-180-14) is local and
    // undone by installing it again, like `uninstall_plugin_version`. Since RD-1260-02 an install
    // takes the repository's package when it is the same plugin signed by the same key and asks
    // for nothing more, so still no key is confirmed; the catalogue also lists the origins, the
    // waiting updates and what only a repository offers, which installs through the preview.
    covered(
        "Choosing the bundled services",
        "Setup wizard, Settings > Plugins > Catalogue",
        &[any("/api/v1/plugins/bundled")],
    ),
    // ---- taken by RD-120-29 ----
    covered(
        "Remote jobs",
        "Remote jobs",
        &[
            only("/api/v1/remote-jobs", "GET"),
            only("/api/v1/remote-jobs/{id}", "DELETE"),
            any("/api/v1/remote-jobs/{id}/choice"),
            any("/api/v1/accounts/{id}/remote-jobs"),
            // An NZB import handed to a provider is a remote job too (RD-191-13); the longer
            // prefix takes it from the NZB import row below.
            any("/api/v1/nzb/imports/{id}/remote-job"),
            // And the NZB behind a queued package, from the Downloads view; the longer prefix
            // takes it from the packages row.
            any("/api/v1/packages/{id}/remote-job"),
            // And every link of a LinkGrabber package (RD-1440-07); the longer prefix takes it
            // from the LinkGrabber packages row.
            any("/api/v1/collector/packages/{id}/remote-job"),
            // And the NZB of a subscription's hit waiting for review (RD-1460-03); the longer
            // prefix takes it from the subscription items row.
            any("/api/v1/subscriptions/items/{id}/remote-job"),
            // Clearing the list (RD-1200-01), behind the question every clearing tool asks
            // first. The tool clears here only: the route's `at_provider` variant stays in the
            // web UI, like the single-job discard below (owner line, confirmed 2026-10-08).
            any("/api/v1/remote-jobs/clear"),
        ],
    ),
    covered(
        "Transfer statistics",
        "Statistics",
        &[any("/api/v1/stats/transfers")],
    ),
    covered(
        "Speed per hoster",
        "Statistics",
        &[any("/api/v1/stats/hosters")],
    ),
    covered(
        "Traffic per Usenet server and its quota",
        "Statistics, Settings > Usenet",
        &[
            any("/api/v1/stats/usenet-servers"),
            any("/api/v1/usenet/servers/{id}/quota"),
        ],
    ),
    // The export too (RD-1730-08): its text is redacted like the diagnostic bundle, so
    // export_log_records hands out less than list_log_records does.
    covered(
        "The log store and its redacted export",
        "Logs",
        &[
            any("/api/v1/diagnostics/logs"),
            any("/api/v1/diagnostics/logs/export"),
        ],
    ),
    // The level the service logs at and an area on debug for a while (RD-1260-12):
    // get_log_level, set_log_level, start_log_debug, stop_log_debug.
    covered(
        "The log level and a debug window",
        "Logs, Settings > System",
        &[
            any("/api/v1/diagnostics/log-level"),
            any("/api/v1/diagnostics/log-level/debug"),
        ],
    ),
    covered("The audit log", "Audit", &[any("/api/v1/audit/records")]),
    covered(
        "Clearing logs, audit records and statistics",
        "Settings > System",
        &[
            any("/api/v1/system/data-reset"),
            any("/api/v1/diagnostics/logs/clear"),
            any("/api/v1/audit/records/clear"),
            any("/api/v1/stats/transfers/clear"),
        ],
    ),
    // Old backups before updates and migrations and compiled plugin code nothing uses
    // (RD-1240-34), the subscription archive's compaction and the database's free pages
    // (RD-1240-35): the preview and the clean-up the start and every day also run.
    covered(
        "Cleaning up update backups, the plugin cache and the database",
        "Settings > System > Retention",
        &[any("/api/v1/system/cleanup")],
    ),
    // Each listed rule carries its origin since RD-1200-05: import, editor, MCP, example
    // (RD-1230-03) or unknown; no rule carries a signature since RD-1230-03.
    covered(
        "Site rules: read and switch",
        "Settings > Site rules",
        &[
            only("/api/v1/site-rules", "GET"),
            any("/api/v1/site-rules/{id}/enabled"),
            any("/api/v1/site-rule-groups"),
        ],
    ),
    // ---- taken by RD-120-31 ----
    // RD-120-29 left this out because every route took multipart and a tool call carries no
    // file. The routes now take the file as base64 in JSON too, on the same path, so the tools
    // are priced by the same `scope_policy` entries the browser upload is.
    covered(
        "Handing in a container file",
        ".torrent / .nzb / .dlc / .rdlinks / .crawljob drop",
        &[
            any("/api/v1/containers/import"),
            any("/api/v1/dlc/import"),
            any("/api/v1/torrents/import"),
            only("/api/v1/nzb/imports", "POST"),
        ],
    ),
    // ---- taken by RD-120-32: everything the interface does ----
    covered(
        "LinkGrabber: candidate-level handling",
        "LinkGrabber",
        &[
            any("/api/v1/collector/candidates"),
            any("/api/v1/collector/entries"),
        ],
    ),
    // RD-1240-09: the rules, their order, applying them to the list; showing a hidden link is
    // a candidate tool under the row above.
    covered(
        "LinkFilter rules",
        "Settings > LinkGrabber",
        &[any("/api/v1/link-filters")],
    ),
    covered(
        "Mirror groups",
        "LinkGrabber",
        &[
            any("/api/v1/collector/candidates/{id}/mirror"),
            any("/api/v1/collector/mirror-preference"),
        ],
    ),
    covered(
        "Reviewing an NZB before it is queued",
        "NZB import",
        &[any("/api/v1/nzb/imports")],
    ),
    covered(
        "NZB import files and enqueue",
        "NZB import",
        &[any("/api/v1/nzb/imports/{id}")],
    ),
    covered(
        "LinkGrabber: package editing and ordering",
        "LinkGrabber",
        &[
            only("/api/v1/collector/packages", "PATCH"),
            any("/api/v1/collector/packages/bulk"),
            any("/api/v1/collector/packages/regroup"),
            any("/api/v1/collector/packages/reorder"),
            any("/api/v1/collector/packages/{id}"),
        ],
    ),
    covered(
        "Ordering the queue by hand",
        "Downloads",
        &[
            any("/api/v1/downloads/reorder"),
            any("/api/v1/packages/reorder"),
        ],
    ),
    covered(
        "Renaming and retargeting queued work",
        "Downloads",
        &[
            only("/api/v1/downloads/{id}", "PATCH"),
            any("/api/v1/packages/{id}"),
            any("/api/v1/packages/{id}/folder"),
            any("/api/v1/packages/bulk"),
        ],
    ),
    covered(
        "Clearing finished work in one sweep",
        "Downloads",
        &[any("/api/v1/packages/clear")],
    ),
    covered(
        "Unpacking on demand",
        "Downloads",
        &[
            any("/api/v1/downloads/extract"),
            any("/api/v1/packages/extract"),
            any("/api/v1/packages/{id}/extract"),
        ],
    ),
    covered(
        "The mirrors of a download and their health",
        "Downloads > transfer details",
        &[any("/api/v1/downloads/{id}/sources")],
    ),
    covered(
        "Torrent detail and seeding",
        "Downloads > torrent panel",
        &[
            any("/api/v1/downloads/{id}/torrent"),
            any("/api/v1/downloads/{id}/seeding"),
            any("/api/v1/categories/{id}/seeding"),
            any("/api/v1/torrents/capabilities"),
            any("/api/v1/torrents/network"),
        ],
    ),
    covered(
        "Rechecking a torrent and moving its files",
        "Downloads > torrent menu",
        &[
            any("/api/v1/downloads/{id}/torrent/recheck"),
            any("/api/v1/downloads/{id}/torrent/move"),
        ],
    ),
    covered(
        "Post-processing inventory and queue",
        "Settings > Post-processing",
        &[
            any("/api/v1/postprocess/"),
            any("/api/v1/packages/{id}/postprocess"),
            any("/api/v1/categories/{id}/postprocess"),
            any("/api/v1/nzb/imports/{id}/postprocess"),
        ],
    ),
    covered(
        "Sort and rename templates for series and films",
        "Settings > Routing > category",
        &[any("/api/v1/postprocess/sort-preview")],
    ),
    covered(
        "Package-name rules, global and per category",
        "Settings > Post-processing; Settings > Routing > category",
        &[any("/api/v1/postprocess/package-name-preview")],
    ),
    covered(
        "Managed external tools",
        "Settings > Tools",
        &[any("/api/v1/system/tools"), any("/api/v1/system/media")],
    ),
    covered(
        "Storage capacity",
        "Settings > Storage",
        &[any("/api/v1/storage/capacity")],
    ),
    covered(
        "File collision policies",
        "Settings > General, Settings > Routing, package editor",
        &[
            any("/api/v1/collision-policies"),
            any("/api/v1/categories/{id}/collision-policy"),
            any("/api/v1/packages/{id}/collision-policy"),
        ],
    ),
    covered(
        "Answering a collision prompt",
        "Downloads",
        &[
            any("/api/v1/collision-prompts"),
            any("/api/v1/downloads/{id}/collision-decision"),
        ],
    ),
    covered(
        "Source and content duplicates",
        "Downloads > package, LinkGrabber",
        &[
            any("/api/v1/downloads/{id}/duplicates"),
            any("/api/v1/duplicates/lookup"),
            any("/api/v1/downloads/{id}/dedupe"),
        ],
    ),
    covered(
        "Storage history, reuse and the content index",
        "Settings > Storage",
        &[
            any("/api/v1/storage/operations"),
            any("/api/v1/storage/reuse"),
            any("/api/v1/storage/link-support"),
            any("/api/v1/storage/content-index"),
        ],
    ),
    // Offered like the other clears: local records only, and `confirmed` is an argument the
    // caller has to set (RD-180-13).
    covered(
        "Clearing the storage history and the content index",
        "Settings > Storage",
        &[
            any("/api/v1/storage/operations/clear"),
            any("/api/v1/storage/content-index/clear"),
        ],
    ),
    // The download history (RD-1100-04): listed and searched, an entry added again, and the
    // clear offered like the other clears, with `confirmed` an argument the caller sets. The
    // export (RD-1240-14) is claimed with it: `list_download_history` pages through the same
    // entries with the same filters, and a file to download is what a person wants, not an agent.
    covered(
        "Download history: search, add again, clear",
        "History",
        &[any("/api/v1/history")],
    ),
    // The licence list and the licence texts beneath it are claimed too: reading the page is the
    // capability, and a thousand dependency rows or two megabytes of licence texts are not an
    // answer an agent needs a tool of its own for.
    covered(
        "About rDownloader",
        "Settings > About",
        &[any("/api/v1/system/about")],
    ),
    covered(
        "Application updates",
        "Settings > System",
        &[any("/api/v1/system/update")],
    ),
    // RD-1240-32: what waits for the next start, and the restart that applies it. Unlike an
    // update it replaces nothing; the session that asked ends and connects again.
    covered(
        "A pending restart and restarting the service",
        "Settings > System",
        &[any("/api/v1/system/restart")],
    ),
    covered(
        "Writing a site rule",
        "Settings > Site rules",
        &[
            only("/api/v1/site-rules", "POST"),
            only("/api/v1/site-rules/{id}", "PUT"),
            only("/api/v1/site-rules/{id}", "DELETE"),
            any("/api/v1/site-rules/test"),
            // The switched-off examples for free sites, written again (RD-1230-03).
            any("/api/v1/site-rules/examples"),
        ],
    ),
    // A series page's releases, chosen before they are resolved (RD-1170-03). The captchas
    // they ask stay a person's, in the broker; the tools report them waiting.
    covered(
        "Choosing a series page's releases before resolving them",
        "LinkGrabber",
        &[any("/api/v1/collector/picks")],
    ),
    // ---- deliberately out: the owner's decision of 2026-09-23 ----
    omitted(
        "Deleting a remote job at the provider",
        "Remote jobs",
        &[any("/api/v1/remote-jobs/{id}/discard")],
        OWNER_LINE,
    ),
    omitted(
        "Signing in, sessions, second factor and API tokens",
        "Login, Settings > Security",
        &[
            any("/api/v1/auth/"),
            any("/api/v1/sessions"),
            any("/api/v1/mfa"),
            // A token's call limit (`/api-tokens/{id}/limits`, RD-1200-04) with it: an agent
            // must not be able to lift the limit it runs under.
            any("/api/v1/api-tokens"),
            any("/api/v1/setup/"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Signing in at a provider",
        "Settings > Accounts",
        &[
            any("/api/v1/accounts/{id}/auth"),
            any("/api/v1/accounts/{id}/browser-session"),
            any("/api/v1/oauth/callback"),
            any("/api/v1/auth-profiles"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Trying a stored credential or destination",
        "several forms",
        &[
            any("/api/v1/accounts/{id}/test"),
            any("/api/v1/usenet/servers/{id}/test"),
            any("/api/v1/remote-credentials/{id}/test"),
            any("/api/v1/object-storage/profiles/{id}/test"),
            any("/api/v1/notifications/targets/{id}/test"),
            any("/api/v1/captcha-config/test"),
            any("/api/v1/auth-profiles/{id}/test"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Remote logins and trusted host keys",
        "Settings > Remote",
        &[any("/api/v1/remote-credentials")],
        OWNER_LINE,
    ),
    omitted(
        "Object storage profiles",
        "Settings > Transfers",
        &[any("/api/v1/object-storage/profiles")],
        OWNER_LINE,
    ),
    // The solver configuration's `allow_plain_http` (RD-1420-01) is part of this route and
    // stays out with it: it decides whether the solver's API key may cross the network
    // unencrypted, which is the person's consent to give, not an agent's.
    omitted(
        "Solving captchas",
        "captcha dialog",
        &[
            any("/api/v1/captchas"),
            any("/api/v1/captcha-config"),
            any("/api/v1/captcha-answerers"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Consent to replay a paid link",
        "LinkGrabber",
        &[
            any("/api/v1/collector/candidates/{id}/replay-consent"),
            any("/api/v1/collector/candidates/{id}/replay-preview"),
        ],
        OWNER_LINE,
    ),
    // RD-160-01: the passphrase is typed once and turned into the key the archives are sealed
    // with; a tool taking it would be the one place it is written down.
    omitted(
        "Full backup passphrase",
        "Settings > Backup",
        &[any("/api/v1/backups/passphrase")],
        OWNER_LINE,
    ),
    // RD-160-03: each step takes the passphrase in again (owner, 2026-09-28); the restore and the
    // settings import also want a session and the password, which no token can give (RD-1190-19).
    omitted(
        "Restoring a full backup",
        "Settings > Backup",
        &[any("/api/v1/backups/restore")],
        OWNER_LINE,
    ),
    omitted(
        "Import and export of a whole area",
        "Settings > Backup",
        &[
            any("/api/v1/settings/export"),
            any("/api/v1/settings/import"),
            any("/api/v1/settings/reset"),
            any("/api/v1/routing/"),
            // The import's preview is claimed with it (the longer prefix of the same family).
            any("/api/v1/site-rules/export"),
            any("/api/v1/site-rules/import"),
            any("/api/v1/automations/export"),
            any("/api/v1/automations/import"),
            any("/api/v1/streams/export"),
            any("/api/v1/streams/import"),
            any("/api/v1/subscriptions/export"),
            any("/api/v1/subscriptions/import"),
            any("/api/v1/link-filters/export"),
            any("/api/v1/link-filters/import"),
            any("/api/v1/audit/export"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Plugin trust and installation",
        "Settings > Plugins",
        &[
            any("/api/v1/plugins/install"),
            any("/api/v1/plugins/keys"),
            any("/api/v1/plugins/revocations"),
            // Which installed build runs is the same decision as installing it (RD-140-02).
            any("/api/v1/plugins/{id}/lifecycle"),
            // Previewing, adding a repository (which approves its key), refreshing (which can
            // install updates set to automatic) and installing from a repository (RD-140-01).
            any("/api/v1/plugins/preview"),
            any("/api/v1/plugins/repositories"),
        ],
        OWNER_LINE,
    ),
    // The same line, applied by RD-120-55 to the thirteen RD-120-32 left unclassified: the part
    // of three of them that meets one of the four marks.
    omitted(
        "Probing an indexer's capabilities",
        "Subscriptions",
        &[
            any("/api/v1/subscriptions/caps"),
            any("/api/v1/subscriptions/{id}/caps"),
        ],
        OWNER_LINE,
    ),
    // RD-180-19: defining an indexer takes its API key in, and its test is the key test the
    // row above keeps out. Searching one and grabbing its hits are covered below.
    omitted(
        "Defining and testing indexers",
        "Settings > Usenet",
        &[
            only("/api/v1/indexers", "POST"),
            any("/api/v1/indexers/{id}"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Approving and fetching a diagnostic bundle",
        "Logs",
        &[
            any("/api/v1/diagnostics/bundle"),
            any("/api/v1/diagnostics/bundles"),
        ],
        OWNER_LINE,
    ),
    omitted(
        "Reconnecting on demand",
        "Settings > Network",
        &[only("/api/v1/reconnect", "POST")],
        OWNER_LINE,
    ),
    // A consequence of the decision above rather than a decision of its own: picking a stored
    // browser profile names one, and the profiles are listed by "Signing in at a provider".
    omitted(
        "Choosing a stored browser profile for queued work",
        "Downloads, LinkGrabber",
        &[
            any("/api/v1/downloads/{id}/auth-profile"),
            any("/api/v1/collector/candidates/{id}/auth-profile"),
        ],
        "Each route names one of the stored browser profiles, and listing those is part of \
         signing in at a provider, which the owner decided on 2026-09-23 to keep out. A tool \
         here would take an id no tool can supply -- the gap RD-120-32 exists to close, not \
         one to open.",
    ),
    // ---- deliberately out: redundant, or not a user-facing capability ----
    omitted(
        "Deleting every site rule at once",
        "Settings > Site rules",
        &[any("/api/v1/site-rules/clear")],
        "Redundant and destructive (RD-1230-03): delete_site_rule removes any rule, one call \
         per id, which an agent can repeat for every rule list_site_rules names. Wiping all of \
         them in one call throws away what the person wrote, and the settings page asks first \
         with the number and advises an export, which is not offered here either; the clear \
         stays the person's own act.",
    ),
    omitted(
        "The desktop capture agent",
        "the agent, not the web UI",
        &[any("/api/v1/capture/")],
        "Not a user-facing capability but the agent's own contract, priced with its own \
         capture: scopes. No api: token reaches it, so a tool over it could not be called. The \
         tray's pause and resume (RD-1100-06) are the capability pause_queue and resume_queue \
         already give MCP, its \"Add all from LinkGrabber\" (RD-1240-07) the one \
         enqueue_collector and enqueue_nzb_import give it, and the clipboard pause and the \
         shortcuts the agent follows (RD-1180-01, RD-1180-03) the one get_ and \
         update_capture_agent_settings give it, which set its game mode too (RD-1240-19) and \
         switch it on and off like the tray's \"Pause while gaming\" (RD-1240-23); the \
         hold and release the agent makes under it are pause_queue, resume_queue, \
         switch_bandwidth_profile and return_to_bandwidth_schedule for a person. What \
         an agent says about its own update on its poll (RD-1210-03) get_update_status reads; \
         installing it is the agent's own decision, never a tool's. The service's update the \
         tray offers (RD-1240-25) is the offer get_update_status shows; installing it stays a \
         person's click, in the interface or in a tray paired with capture:server_update, for \
         the reasons \"Installing an update\" gives. The agent's link page (RD-1390-02) is \
         local to the agent, on its Click'n'Load port, and comes before any token, so no tool \
         can reach it; its tray entry \"Link capture agent\" is the command link, whose \
         shortcut update_capture_agent_settings sets. \"Start at login\" (RD-1390-03) \
         switches the agent's own login entry on the person's desktop, which no tool reaches \
         either; its command autostart takes a shortcut the same way.",
    ),
    omitted(
        "Controlling one download by its own route",
        "Downloads",
        &[
            any("/api/v1/downloads/{id}/pause"),
            any("/api/v1/downloads/{id}/resume"),
            any("/api/v1/downloads/{id}/cancel"),
            any("/api/v1/downloads/{id}/reset"),
            only("/api/v1/downloads/{id}", "DELETE"),
        ],
        "control_downloads already does all five for one id or many, over the bulk route. A \
         second spelling of the same act is one more thing for a model to choose between and \
         nothing it could not do before.",
    ),
    omitted(
        "The live rate series",
        "Downloads chart",
        &[any("/api/v1/downloads/rates")],
        "A chart's data series, sampled per second. get_status_summary answers how fast the \
         queue is going in one number, get_bandwidth_status the limit the chart draws, and get_transfer_stats answers it over time; the \
         state and bytes of the entries at work are list_downloads' own; the \
         queued files waiting for their host are list_downloads' waiting_for_host, those a \
         running reconnect holds are its paused_for_reconnect, and the \
         Usenet connections at work (RD-1270-21) are list_downloads' connections and \
         list_usenet_servers' busy_connections.",
    ),
    omitted(
        "Editing bandwidth profiles and the weekly schedule",
        "Settings > Bandwidth",
        &[any("/api/v1/bandwidth/")],
        "The limit in force is in the settings document, which update_settings writes. \
         Profiles and the weekly schedule are a calendar grid, and a schedule edited by \
         something that cannot see it is how a quiet hour lands on the wrong day. Reading the \
         status, listing the profiles and switching one on for a while are tools (RD-190-20).",
    ),
    omitted(
        "The health probe",
        "-",
        &[any("/api/v1/health")],
        "Public by design: a load balancer asks it without a token, so no permission prices \
         it, and mcp::tool_scope refuses a tool priced by a public route rather than making \
         it free. What it answers -- the service is up, its name and version -- is what the \
         MCP initialize handshake already carries in its server_info.",
    ),
    omitted(
        "The event stream",
        "-",
        &[any("/api/v1/events")],
        "Not a capability but the channel the interface listens on to know when to read again \
         (RD-1480-09): a tool call has one answer, and a stream that stays open has none. What \
         an event announces, the list tools read -- list_downloads, get_status_summary and \
         their neighbours -- at the same permission area.",
    ),
    // ---- RD-180-02, RD-180-03 ----
    omitted(
        "Stopping the service and the backup before an update",
        "-",
        &[
            any("/api/v1/system/shutdown"),
            any("/api/v1/system/update/prepare"),
        ],
        "Refused from anywhere but the machine the service runs on, and meant for the \
         launchers and the updater there. A tool that stops the service ends the MCP session \
         that called it, and the backup before an update is the first step of a version \
         switch that no agent performs.",
    ),
    omitted(
        "Setting a new administrator password without the current one",
        "-",
        &[only("/api/v1/auth/password/reset", "POST")],
        "rdownloader auth reset-password on the machine the service runs on, and nothing else \
         (RD-190-24): only the local control token opens the route, from this machine. \
         Whoever holds the data directory may recover the installation; an agent that merely \
         reaches the service must not be able to replace the password and end every session.",
    ),
    omitted(
        "Installing an update",
        "Settings > System",
        &[
            any("/api/v1/system/update/download"),
            any("/api/v1/system/update/install"),
            any("/api/v1/system/update/request"),
        ],
        "Installing stops the service, replaces its program and starts it again: the MCP \
         session that asked ends with the process, and a version switch is the administrator's \
         decision in the interface, not an agent's. Downloading the update ahead of it is the \
         first step of that install and nothing else. Asking a container's update helper takes a \
         signed-in session and the password typed again, which no agent has. get_update_status \
         shows what a download, an install or the helper is doing.",
    ),
    // ---- taken by RD-120-55: the thirteen RD-120-32 left unclassified ----
    // Checked one by one against the four marks of the owner's line. Where a part of one meets
    // a mark, that part is its own row under the owner's decisions above, and what is left is
    // here. The verdict per capability is in the RD-120-55 job file.
    covered(
        "Which providers can take a remote job",
        "Remote jobs",
        &[any("/api/v1/remote-jobs/providers")],
    ),
    covered(
        "Power actions",
        "Settings > Power",
        &[any("/api/v1/power/")],
    ),
    covered(
        "Plugin execution history",
        "Settings > Plugins",
        &[any("/api/v1/plugins/{id}/executions")],
    ),
    covered(
        "Plugin updates and repository offers",
        "Settings > Plugins",
        &[any("/api/v1/plugins/updates")],
    ),
    // The switch for all plugins (RD-191-10). Unlike one plugin's version choice, which sits
    // with installing, it was asked for with its tools: it grants nothing an update could not
    // already get from a plugin set to automatic, and new permissions still wait for a click.
    covered(
        "Automatic updates for all plugins",
        "Settings > Plugins",
        &[any("/api/v1/plugins/updates/settings")],
    ),
    covered(
        "Plugin message catalogues",
        "the interface itself",
        &[any("/api/v1/plugins/i18n")],
    ),
    // RD-1270-04: the vocabulary names the storage threshold's `change`; get_automation_vocabulary
    // and create_automation say what it means, the routes are the same. RD-1270-18: likewise its
    // `storage_target`, the key (root id or `fallback`) get_storage_capacity lists as `target`.
    // RD-1290-04: the queue's three triggers come with the vocabulary; get_automation_vocabulary
    // and create_automation describe them and `source` for a pause.
    covered(
        "Automation history, vocabulary and dry run",
        "Automation",
        &[
            any("/api/v1/automations/runs"),
            any("/api/v1/automations/vocabulary"),
            any("/api/v1/automations/dry-run"),
            any("/api/v1/automations/{id}/versions"),
        ],
    ),
    // RD-1250-01: the catalogue names each destination's settings, free text included; the name
    // stays the one RD-120-55 pinned.
    covered(
        "Notification history and the destination catalogue",
        "Settings > Notifications",
        &[
            any("/api/v1/notifications/deliveries"),
            any("/api/v1/notifications/destinations"),
        ],
    ),
    covered(
        "Clearing the notification history and discarding pending notifications",
        "Settings > Notifications",
        &[
            any("/api/v1/notifications/deliveries/clear"),
            any("/api/v1/notifications/deliveries/discard-pending"),
        ],
    ),
    covered(
        "Subscription items, runs and forced polls",
        "Subscriptions",
        &[
            any("/api/v1/subscriptions/items"),
            any("/api/v1/subscriptions/review-summary"),
            any("/api/v1/subscriptions/{id}/disable"),
            any("/api/v1/subscriptions/{id}/enable"),
            any("/api/v1/subscriptions/{id}/history"),
            any("/api/v1/subscriptions/{id}/items"),
            any("/api/v1/subscriptions/{id}/poll"),
            any("/api/v1/subscriptions/{id}/runs"),
        ],
    ),
    // RD-180-19: the key is used, never shown -- a hit's address carries a placeholder where
    // it stands -- and a grab ends as an NZB import waiting for review, like `import_nzb`.
    // RD-1100-03: Torznab indexers and the TV and film searches with their ids go through the
    // same two tools; a torrent hit ends as a LinkGrabber package, like a pasted magnet.
    covered(
        "Searching Newznab and Torznab indexers and taking hits into the LinkGrabber",
        "LinkGrabber > Indexer search",
        &[
            only("/api/v1/indexers", "GET"),
            only("/api/v1/indexers/{id}", "GET"),
            any("/api/v1/indexers/search"),
            any("/api/v1/indexers/grab"),
        ],
    ),
    covered(
        "Stream schedules, runs and recording now",
        "Streams",
        &[
            any("/api/v1/streams/schedules"),
            any("/api/v1/streams/runs"),
            any("/api/v1/streams/record"),
        ],
    ),
    covered(
        "The diagnostic bundle: preview",
        "Logs",
        &[any("/api/v1/diagnostics/bundle/preview")],
    ),
    covered("Metrics", "-", &[any("/api/v1/metrics")]),
    covered(
        "Reconnect status",
        "Settings > Network",
        &[only("/api/v1/reconnect", "GET")],
    ),
    covered(
        "The hosters one account covers",
        "Settings > Accounts",
        &[any("/api/v1/accounts/{id}/hosters")],
    ),
    covered(
        "Trying a routing regular expression",
        "Settings > Routing",
        &[any("/api/v1/category-rules/test-regex")],
    ),
    // ---- RD-190-20 ----
    covered(
        "Pausing the whole queue for a while",
        "Downloads, transfer rail",
        &[any("/api/v1/queue/pause")],
    ),
    covered(
        "Switching a bandwidth profile by hand, and the bandwidth status",
        "Settings > Bandwidth",
        &[
            any("/api/v1/bandwidth/manual"),
            any("/api/v1/bandwidth/status"),
            only("/api/v1/bandwidth/profiles", "GET"),
        ],
    ),
    // ---- RD-1100-01 ----
    covered(
        "A package's own speed limit",
        "Downloads > package editor",
        &[any("/api/v1/packages/{id}/speed-limit")],
    ),
    // ---- RD-1240-14 ----
    covered(
        "A package's \"not before\"",
        "Downloads > package menu",
        &[any("/api/v1/packages/{id}/start-after")],
    ),
    // ---- RD-1390-07 ----
    covered(
        "Resetting a failed package completely",
        "Downloads > package menu",
        &[any("/api/v1/packages/{id}/reset")],
    ),
    covered(
        "Finding packages and files by name",
        "Search palette",
        &[any("/api/v1/queue/search")],
    ),
    // ---- RD-1210-01 ----
    covered(
        "Exporting packages as a link file",
        "Downloads and LinkGrabber, selection bar and package menu",
        &[any("/api/v1/packages/export")],
    ),
    // RD-1250-05: `check_now` resolves at once; the same route and tool carry it.
    covered(
        "Resolving downloads again with the plugin installed now, at once if asked",
        "Downloads, selection bar and package menu",
        &[any("/api/v1/downloads/reresolve")],
    ),
    // ---- RD-1210-02 ----
    // Read with get_queue_pause, which names the mark beside the pause it will set.
    covered(
        "The queue's stop mark",
        "Downloads, row menu and transfer rail",
        &[any("/api/v1/queue/stop-mark")],
    ),
    // ---- RD-1240-30 ----
    // A profile's `pause_downloads` is edited with the profile, in the interface like the rest of
    // it; list_bandwidth_profiles and get_bandwidth_status read it.
    covered(
        "A package's download window",
        "Downloads > package menu",
        &[any("/api/v1/packages/{id}/download-window")],
    ),
    covered(
        "A category's download window",
        "Settings > Routing > category editor",
        &[any("/api/v1/categories/{id}/download-window")],
    ),
    // ---- RD-1260-10 ----
    omitted(
        "Click'n'Load from the browser extension",
        "the browser extension, not the web UI",
        &[any("/api/v1/capture/click-and-load")],
        "A hand-over from the browser, not a capability: the extension takes a hoster page's \
         Click'n'Load request in place of the desktop agent and passes its fields on under its \
         capture token, which no api: token is. What it ends in, links with their package and \
         password in the LinkGrabber, collect_links already gives an agent, without an encrypted \
         payload or a jk script to have evaluated.",
    ),
    // ---- RD-1280-01 ----
    // Empties a store, so the tool asks the person first (`crate::confirm` in rd-api-mcp).
    covered(
        "Resetting an automation's version history",
        "Automation > version history",
        &[any("/api/v1/automations/{id}/versions/reset")],
    ),
];

/// The capability a `(path, method)` belongs to, by longest claim.
///
/// Returns `None` only for an operation no capability claims, which the tests below do not allow
/// to exist.
pub(crate) fn capability_for(path: &str, method: &Method) -> Option<&'static Capability> {
    let mut best: Option<(&'static Capability, usize, bool)> = None;
    for capability in COVERAGE {
        for claim in capability.claims {
            if !path.starts_with(claim.prefix) {
                continue;
            }
            let specific = match claim.method {
                Some(claimed) => {
                    if claimed != method.as_str() {
                        continue;
                    }
                    true
                }
                None => false,
            };
            let better = match best {
                None => true,
                Some((_, length, was_specific)) => {
                    (claim.prefix.len(), specific) > (length, was_specific)
                }
            };
            if better {
                best = Some((capability, claim.prefix.len(), specific));
            }
        }
    }
    best.map(|(capability, _, _)| capability)
}

/// The tools that reach a capability, read from [`rd_api_mcp::TOOL_POLICY`] and
/// [`rd_api_mcp::TOOL_ALSO_REACHES`] rather than written down a second time.
///
/// `list_configuration` is one tool over six routes, so its sections are folded in here too;
/// otherwise the provider table would read as uncovered while a tool plainly lists it.
pub(crate) fn tools_for(capability: &Capability) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    let mut note = |name: &'static str, path: &str, method: &Method| {
        if let Some(found) = capability_for(path, method)
            && std::ptr::eq(found, capability)
            && !names.contains(&name)
        {
            names.push(name);
        }
    };
    for entry in rd_api_mcp::TOOL_POLICY
        .iter()
        .chain(rd_api_mcp::TOOL_ALSO_REACHES)
    {
        note(entry.tool, entry.path, &entry.method);
    }
    for &(_, path) in rd_api_mcp::CONFIG_SECTION_ROUTES {
        note("list_configuration", path, &Method::GET);
    }
    names.sort_unstable();
    names
}

/// The markers the generated table sits between in `crates/rd-api/mcp-coverage.md`.
const BEGIN: &str = "<!-- BEGIN generated: scripts/mcp-coverage.sh -->";
const END: &str = "<!-- END generated -->";

/// The comparison, as `crates/rd-api/mcp-coverage.md` carries it.
///
/// Generated rather than written, because a hand-kept table is wrong by the time it is
/// committed. Every column comes from a source that is itself checked: the operation counts
/// from [`crate::openapi_document`], the tool names from [`rd_api_mcp::TOOL_POLICY`], the decision
/// and its reason from [`COVERAGE`].
fn markdown(documented: &[(String, Method)]) -> String {
    let mut out = String::new();
    let counted = |capability: &Capability| -> usize {
        documented
            .iter()
            .filter(|(path, method)| {
                capability_for(path, method).is_some_and(|found| std::ptr::eq(found, capability))
            })
            .count()
    };

    let covered_count = COVERAGE
        .iter()
        .filter(|capability| capability.decision == Decision::Covered)
        .count();
    let owner_count = COVERAGE
        .iter()
        .filter(|capability| capability.decision == Decision::Omitted(OWNER_LINE))
        .count();
    out.push_str(&format!(
        "{BEGIN}\n\n**{} capabilities, {} covered by a tool, {} deliberately out ({} of them on \
         the owner's line of 2026-09-23).** {} REST operations, {} MCP tools. Regenerate \
         with `scripts/mcp-coverage.sh`; `mcp::coverage` fails the build if an operation \
         belongs to no capability.\n\n",
        COVERAGE.len(),
        covered_count,
        COVERAGE.len() - covered_count,
        owner_count,
        documented.len(),
        rd_api_mcp::TOOL_POLICY.len(),
    ));

    out.push_str("### Covered\n\n| Capability | Surface | REST ops | MCP tools |\n| --- | --- | --: | --- |\n");
    for capability in COVERAGE {
        if capability.decision != Decision::Covered {
            continue;
        }
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            capability.name,
            capability.surface,
            counted(capability),
            tools_for(capability)
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }

    out.push_str("\n### Deliberately out\n\n| Capability | Surface | REST ops | Why not |\n| --- | --- | --: | --- |\n");
    for capability in COVERAGE {
        let Decision::Omitted(why) = capability.decision else {
            continue;
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            capability.name,
            capability.surface,
            counted(capability),
            why.split_whitespace().collect::<Vec<_>>().join(" "),
        ));
    }
    out.push_str(&format!("\n{END}"));
    out
}

#[cfg(test)]
#[path = "mcp_coverage_tests.rs"]
mod tests;

/// The table in `crates/rd-api/mcp-coverage.md` and this module are one thing described twice;
/// keep them equal.
///
/// Same arrangement as `rd_core::failpoint` and `crates/rd-core/recovery-matrix.md`, and for
/// the same reason: a comparison table that has drifted from the code reads as a statement about
/// what is covered, and a reader has no way to tell it stopped being true. The table is
/// generated by [`markdown`] and spliced in by `scripts/mcp-coverage.sh`; this fails the build
/// when the two disagree, naming the script rather than asking anyone to edit the table by hand.
#[cfg(test)]
#[path = "mcp_coverage_doc_tests.rs"]
mod doc_tests;
