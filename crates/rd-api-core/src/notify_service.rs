//! The notification hub's two background loops (RD-050-14).
//!
//! One subscribes to the event bus and turns matching events into queued deliveries - a burst of
//! links arriving or of downloads starting into one (RD-1240-17); the other works the queue.
//! They are separate so a hanging target can never delay the event stream, and every target
//! gets its own task so one dead endpoint does not block the rest.

use std::{collections::HashSet, sync::Arc, time::Duration};

use rd_core::NotificationTargetId;
use rd_notify::{
    Attempt, Delivery, DeliveryState, Message, NotificationEvent, NotificationLanguage,
    NotificationTarget, Subject, TargetConfig, Text, Words,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::event_barrier::{BarrierRequests, EventBarrier};

mod bursts;
mod delivery;
#[cfg(test)]
mod delivery_tests;
mod events;
mod placeholders;
#[cfg(test)]
mod removal_tests;
mod told;
#[cfg(test)]
mod told_tests;
// The package rule is the automations' too (RD-1270-03).
pub(crate) mod transitions;
mod web_push;

/// How often the delivery queue is swept.
const SWEEP: Duration = Duration::from_secs(5);

/// Newest deliveries returned by the history endpoint by default.
pub const DEFAULT_HISTORY: u32 = 100;

struct Inner {
    database: rd_db::Database,
    secrets: rd_secrets::SecretStore,
    power: rd_power::PowerService,
    /// The active profile's traffic budget, read for the budget placeholders (RD-1290-02).
    bandwidth: rd_scheduler::BandwidthService,
    /// Where the notification-destination plugins are installed, and the host they reach the
    /// outside world through.
    plugins: rd_plugin_host::PluginInstaller,
    plugin_host: Arc<dyn rd_plugin_api::ResolverHost>,
    /// Compiled on first use rather than at startup. Compiling a component costs a few
    /// milliseconds, an installation with no such target never pays it, and a newly installed
    /// plugin needs a restart before it can be built anyway — the same rule the resolvers and
    /// the intake parsers follow.
    notifiers: tokio::sync::OnceCell<Arc<rd_plugin_ext::NotifierPlugins>>,
    /// Targets currently being delivered to, so one slow endpoint is not attempted twice
    /// in parallel and cannot hold up the others.
    in_flight: Mutex<HashSet<NotificationTargetId>>,
    /// Links arriving and downloads starting, folded until their burst closes (RD-1240-17).
    bursts: Mutex<rd_notify::Coalescer>,
    shutdown: CancellationToken,
    barrier: EventBarrier,
    /// The other end of `barrier`, until the event loop takes it.
    asked: std::sync::Mutex<Option<BarrierRequests>>,
}

/// Cloneable handle of the notification hub.
#[derive(Clone)]
pub struct NotificationService {
    inner: Arc<Inner>,
}

impl NotificationService {
    #[must_use]
    pub fn start(
        database: rd_db::Database,
        secrets: rd_secrets::SecretStore,
        power: rd_power::PowerService,
        bandwidth: rd_scheduler::BandwidthService,
        plugins: rd_plugin_host::PluginInstaller,
        plugin_host: Arc<dyn rd_plugin_api::ResolverHost>,
    ) -> Self {
        let service = Self::idle(database, secrets, power, bandwidth, plugins, plugin_host);
        crate::background::supervised("notification_events", service.clone().watch_events());
        service.start_delivering();
        service
    }

    /// The hub without its two loops: what a test sweeps by hand or only sends through.
    pub(crate) fn idle(
        database: rd_db::Database,
        secrets: rd_secrets::SecretStore,
        power: rd_power::PowerService,
        bandwidth: rd_scheduler::BandwidthService,
        plugins: rd_plugin_host::PluginInstaller,
        plugin_host: Arc<dyn rd_plugin_api::ResolverHost>,
    ) -> Self {
        let (barrier, asked) = EventBarrier::new();
        Self {
            inner: Arc::new(Inner {
                database,
                secrets,
                power,
                bandwidth,
                plugins,
                plugin_host,
                notifiers: tokio::sync::OnceCell::new(),
                in_flight: Mutex::new(HashSet::new()),
                bursts: Mutex::new(rd_notify::Coalescer::default()),
                shutdown: CancellationToken::new(),
                barrier,
                asked: std::sync::Mutex::new(Some(asked)),
            }),
        }
    }

    /// Whether every event sent so far has been told or was not worth telling (RD-1730-05): the
    /// name and the folder of a package are read when its event is.
    pub async fn caught_up(&self) -> bool {
        self.inner.barrier.passed().await
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// The installed notification-destination plugins, compiled on first use.
    ///
    /// A failure to load costs the plugin targets and nothing else: the built-in kinds keep
    /// delivering, which is why this answers with an empty set rather than an error.
    pub async fn notifiers(&self) -> Arc<rd_plugin_ext::NotifierPlugins> {
        Arc::clone(
            self.inner
                .notifiers
                .get_or_init(|| async {
                    match rd_plugin_ext::NotifierPlugins::load(
                        &self.inner.plugins,
                        Some(Arc::clone(&self.inner.plugin_host)),
                        rd_plugin_host::ExecutionLog::new(self.inner.database.clone()),
                    )
                    .await
                    {
                        Ok(plugins) => Arc::new(plugins),
                        Err(error) => {
                            tracing::warn!(%error, "could not load notification destination plugins");
                            Arc::new(rd_plugin_ext::NotifierPlugins::none())
                        }
                    }
                })
                .await,
        )
    }

    /// Delivers through a plugin destination, or reports why it could not.
    ///
    /// Separate from `rd_notify::send` because a plugin runs in the host's sandbox, which
    /// `rd-notify` deliberately knows nothing about. What comes back is the same `Attempt`,
    /// so the retry policy above does not care which transport answered. `package_path` is
    /// the finished package's folder the delivery was queued with (RD-1250-01); only a plugin
    /// destination is told it.
    async fn deliver_through_plugin(
        &self,
        target: &NotificationTarget,
        config: &TargetConfig,
        message: &Message,
        package_path: Option<&str>,
    ) -> Attempt {
        let Some(plugin_id) = config.plugin_id.as_deref().filter(|id| !id.is_empty()) else {
            return Attempt::could_not_deliver("this destination names no plugin", false);
        };
        // The event name as the contract spells it: the same `snake_case` the REST API and
        // the automation triggers use, so a plugin and a webhook receiver see one vocabulary.
        let event = serde_json::to_string(&message.event).unwrap_or_default();
        // Checked when the target was saved (RD-170-09); anything unreadable here falls back to
        // the destination's defaults rather than failing the delivery.
        let settings =
            rd_plugin_host::extension::settings_from_config(&target.config).unwrap_or_default();
        let delivery = rd_plugin_host::extension::Delivery {
            title: &message.title,
            body: &message.body,
            event: event.trim_matches('"'),
            severity: severity_name(message.event.severity()),
            idempotency_key: &message.idempotency_key,
            destination: &target.endpoint,
            secret_ref: target.secret_ref.as_deref(),
            settings: &settings,
            package_path,
        };
        match self.notifiers().await.deliver(plugin_id, delivery).await {
            Some(Ok(())) => Attempt::succeeded(),
            Some(Err(error)) => plugin_failure(&error),
            // The plugin was removed or never installed. Retrying cannot fix that, and a
            // target that keeps trying for days hides the actual problem.
            None => Attempt::could_not_deliver(
                format!("no installed notification destination with id {plugin_id}"),
                false,
            ),
        }
    }

    /// Sends one message to a target right now, for the test action.
    pub async fn test_target(&self, target: &NotificationTarget) -> Attempt {
        let language = notification_language(&self.inner.database).await;
        let title = Text::new("test.title").say(language);
        let body = Text::new("test.body").say(language);
        let mut payload = serde_json::json!({ "event": "test", "title": title, "body": body });
        Subject::now().describe(&mut payload);
        let message = Message {
            title,
            body,
            event: NotificationEvent::PackageCompleted,
            idempotency_key: format!("test:{}", target.id),
            payload,
        };
        // A test names no package, so a media server refreshes its whole library.
        self.send_now(target, &message, None, true).await
    }

    /// One attempt at handing `message` to `target`, by the transport its kind has: the one way
    /// out for a rule's delivery, the test action and an automation (RD-1650-13).
    ///
    /// `package_path` is the finished package's folder, which only a plugin destination is told.
    /// `every_browser` reaches each browser that turned push on, whatever events it chose for
    /// the rules; the test action and an automation name the target themselves.
    pub(crate) async fn send_now(
        &self,
        target: &NotificationTarget,
        message: &Message,
        package_path: Option<&str>,
        every_browser: bool,
    ) -> Attempt {
        let config = target_config(target);
        match target.kind {
            rd_notify::TargetKind::Plugin => {
                return self
                    .deliver_through_plugin(target, &config, message, package_path)
                    .await;
            }
            rd_notify::TargetKind::WebPush => {
                return self.deliver_web_push(message, every_browser).await;
            }
            rd_notify::TargetKind::Webhook
            | rd_notify::TargetKind::Smtp
            | rd_notify::TargetKind::Apprise => {}
        }
        let secret = match self.resolve_secret(target).await {
            Ok(secret) => secret,
            Err(unreadable) => return unreadable,
        };
        let vendor = vendor_directory(&self.inner.database).await;
        rd_notify::send(
            &webhook_reach(target),
            target,
            &config,
            message,
            secret.as_ref(),
            vendor.as_deref(),
        )
        .await
    }

    /// The target's secret. One the vault holds but cannot open ends the attempt with
    /// `secret.unreadable` and is not retried: sending without it only earns a refusal that
    /// hides the cause (RD-1240-36).
    async fn resolve_secret(
        &self,
        target: &NotificationTarget,
    ) -> Result<Option<secrecy::SecretString>, Attempt> {
        let Some(reference) = target.secret_ref.as_deref() else {
            return Ok(None);
        };
        match self.inner.secrets.get(reference).await {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if rd_secrets::is_unreadable(&error) => {
                tracing::warn!(target = %target.name, code = rd_secrets::SECRET_UNREADABLE, "{error}");
                Err(Attempt::could_not_deliver(error.to_string(), false))
            }
            Err(error) => {
                tracing::warn!(target = %target.name, %error, "target secret is unreadable");
                Ok(None)
            }
        }
    }
}

/// What one attempt leaves the delivery as, and when it is tried next.
///
/// A failure the transport or the plugin calls permanent ends the delivery on the spot; only
/// a retryable one walks the backoff until the attempt limit.
fn settle(
    outcome: &Attempt,
    attempt: u32,
    now: rd_core::Timestamp,
) -> (DeliveryState, Option<rd_core::Timestamp>) {
    if outcome.ok {
        (DeliveryState::Delivered, None)
    } else if outcome.retryable {
        match rd_notify::next_attempt_at(attempt, now) {
            Some(next) => (DeliveryState::Retrying, Some(next)),
            None => (DeliveryState::Failed, None),
        }
    } else {
        (DeliveryState::Failed, None)
    }
}

/// A failed plugin delivery as an attempt, retryable only when the plugin says so.
///
/// The plugin reports what kind of failure it was (RD-120-62): a rejected Telegram token or a
/// deleted Discord webhook is `auth_required` or `permanent`, and trying it six times over
/// half an hour only delays the "Failed" the user needs to see. An error that carries no
/// category — a trap, a component that would not instantiate — says nothing about the
/// destination and stays retryable, as every plugin failure was before.
fn plugin_failure(error: &anyhow::Error) -> Attempt {
    let failure = error.downcast_ref::<rd_core::Failure>();
    let retryable = failure.is_none_or(|failure| failure.category.is_retryable());
    // The plugin host's HTTP gate words its failure for a resolver ("Resolver HTTP error: …"),
    // and a notification destination is none (RD-1240-33): the history says what failed, and
    // its row names the destination.
    let detail = failure
        .filter(|failure| failure.code.as_deref() == Some(PLUGIN_HTTP_ERROR))
        .and_then(|failure| failure.params.get("error"))
        .map_or_else(|| error.to_string(), |cause| format!("HTTP error: {cause}"));
    Attempt::could_not_deliver(detail, retryable)
}

/// The plugin host's code for a request a plugin made that failed on the way.
const PLUGIN_HTTP_ERROR: &str = "plugin.http_error";

/// The address rule a webhook to `target` keeps to (audit 2026-10-05, S2): an address the
/// person entered, so their own network and a receiver on this machine are reachable, while
/// link-local and rDownloader's own listeners are not — the rule a plugin destination keeps to.
/// An endpoint that is no URL gets no loopback; its send fails on the address anyway.
fn webhook_reach(target: &NotificationTarget) -> rd_http::AddressPolicy {
    url::Url::parse(target.endpoint.trim()).map_or_else(
        |_| rd_http::AddressPolicy::new(true),
        |url| rd_plugin_host::entered_address_policy(&url),
    )
}

/// The vendor folder configured under Settings → Tools, which the apprise lookup searches
/// first, the same as every other helper binary (RD-120-62).
///
/// Read per delivery rather than held, so a changed setting applies to the next attempt
/// without a restart. An unreadable setting falls back to the built-in folders.
pub async fn vendor_directory(database: &rd_db::Database) -> Option<String> {
    match database
        .service_setting_field::<String>("vendor_directory")
        .await
    {
        Ok(vendor) => vendor.filter(|vendor| !vendor.trim().is_empty()),
        Err(error) => {
            tracing::warn!(%error, "vendor directory setting is unreadable");
            None
        }
    }
}

/// The language of the built-in wording (RD-1480-11), read when something is queued or sent, so
/// a changed setting applies to the next notification. English while none is chosen, and when the
/// setting cannot be read.
pub async fn notification_language(database: &rd_db::Database) -> NotificationLanguage {
    match database
        .service_setting_field::<NotificationLanguage>("notification_language")
        .await
    {
        Ok(language) => language.unwrap_or_default(),
        Err(error) => {
            tracing::warn!(%error, "the notification language setting is unreadable");
            NotificationLanguage::default()
        }
    }
}

/// A classified bus event: the notification event, its category, its title and its body, in no
/// language yet.
type Classified = (NotificationEvent, Option<rd_core::CategoryId>, Text, Text);

/// The `budget_exhausted` notification for a `bandwidth.changed` event that reports the
/// active profile's traffic budget running out.
///
/// The scheduler announces the transition once, not every sample (`entity: "budget"`,
/// `exhausted: true`); every other `bandwidth.changed` — a profile edit, a schedule save, a
/// profile switch, the budget coming back at the next period — notifies nobody.
fn budget_exhausted(payload: &serde_json::Value) -> Option<Classified> {
    if payload.get("entity").and_then(serde_json::Value::as_str) != Some("budget")
        || payload
            .get("exhausted")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
    {
        return None;
    }
    let monthly = payload.get("period").and_then(serde_json::Value::as_str) == Some("monthly");
    let limit = payload
        .get("limit_bytes")
        .and_then(serde_json::Value::as_u64);
    let body = match (monthly, limit) {
        (true, Some(limit)) => Text::new("budget_exhausted.body_monthly_of").with("limit", limit),
        (true, None) => Text::new("budget_exhausted.body_monthly"),
        (false, Some(limit)) => Text::new("budget_exhausted.body_daily_of").with("limit", limit),
        (false, None) => Text::new("budget_exhausted.body_daily"),
    };
    Some((
        NotificationEvent::BudgetExhausted,
        None,
        Text::new("budget_exhausted.title"),
        body,
    ))
}

/// The `usenet_quota_reached` notification for a `usenet.changed` event that reports a server's
/// quota used up (RD-1100-05).
///
/// The flush that crosses the limit announces it once, in the transaction that marks it
/// (`resource: "usenet_quota"`, `quota_reached: true`); every other `usenet.changed` — a server
/// edit, a quota set or reset — notifies nobody.
fn usenet_quota_reached(payload: &serde_json::Value) -> Option<Classified> {
    if payload.get("resource").and_then(serde_json::Value::as_str) != Some("usenet_quota")
        || payload
            .get("quota_reached")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
    {
        return None;
    }
    let name: Words = payload
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map_or_else(|| Text::new("usenet_quota.unnamed").into(), Words::from);
    let limit = payload
        .get("limit_bytes")
        .and_then(serde_json::Value::as_u64);
    let paused = payload.get("action").and_then(serde_json::Value::as_str) == Some("pause");
    let body = match (paused, limit) {
        (true, Some(limit)) => Text::new("usenet_quota.body_pause_of").with("limit", limit),
        (true, None) => Text::new("usenet_quota.body_pause"),
        (false, Some(limit)) => Text::new("usenet_quota.body_fill_of").with("limit", limit),
        (false, None) => Text::new("usenet_quota.body_fill"),
    };
    Some((
        NotificationEvent::UsenetQuotaReached,
        None,
        Text::new("usenet_quota.title").with("name", name.clone()),
        body.with("name", name),
    ))
}

/// A target's config, falling back to defaults when the stored JSON does not parse.
fn target_config(target: &NotificationTarget) -> TargetConfig {
    serde_json::from_value(target.config.clone()).unwrap_or_default()
}

/// The severity of an event as the plugin contract spells it.
fn severity_name(severity: rd_notify::Severity) -> &'static str {
    match severity {
        rd_notify::Severity::Info => "info",
        rd_notify::Severity::Warning => "warning",
        rd_notify::Severity::Error => "error",
    }
}

#[cfg(test)]
#[path = "notify_service_tests.rs"]
mod tests;
