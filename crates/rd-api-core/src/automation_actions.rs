//! Executing one automation action.
//!
//! Each action reaches exactly one capability and nothing else. There is no "run a command"
//! action and no way to name a path: a script is a file name inside the configured scripts
//! directory, a webhook is one of the configured notification targets, and the queue actions
//! go through the scheduler like every other pause or resume.

use rd_automation::Action;
use rd_core::PackageId;

/// Everything an action may reach.
#[derive(Clone)]
pub(crate) struct ActionContext {
    pub database: rd_db::Database,
    /// The hub a rule's notification goes out through; a webhook or notify action takes the same
    /// way (RD-1650-13), so it reaches the targets a rule reaches.
    pub notifications: crate::notify_service::NotificationService,
    pub scheduler: rd_scheduler::SchedulerHandle,
    pub extraction: rd_extract::ExtractionService,
    /// The LinkGrabber's intake, for `add_links`; absent only in a test that dispatches
    /// nothing, where the action then fails as a retryable error.
    pub links: Option<crate::automation_links::LinkIntake>,
}

/// Runs one action. `Err` is retryable; the caller decides when to give up.
///
/// `delivery_key` names this action of this run -- the run's id and the action's index -- and
/// is the idempotency key a webhook or notify action sends, the same on every retry.
pub(crate) async fn execute(
    context: &ActionContext,
    action: &Action,
    package_id: Option<PackageId>,
    trigger: rd_automation::Trigger,
    delivery_key: &str,
) -> anyhow::Result<()> {
    match action {
        Action::PausePackage => queue_action(context, package_id, true).await,
        Action::ResumePackage => queue_action(context, package_id, false).await,
        Action::SetCategory { category_id } => {
            set_category(context, package_id, *category_id).await
        }
        Action::Script { name } => script(context, name, package_id, trigger).await,
        Action::Webhook { target_id } => {
            let about = About {
                package_id,
                trigger,
                delivery_key,
            };
            send(context, *target_id, &about, None).await
        }
        Action::SetPriority { priority } => set_priority(context, package_id, *priority).await,
        Action::PauseQueue => pause_queue(context).await,
        Action::StartQueue => start_queue(context).await,
        Action::ExtractPackage => extract(context, package_id).await,
        Action::Notify { target_id, message } => {
            let about = About {
                package_id,
                trigger,
                delivery_key,
            };
            send(context, *target_id, &about, Some(message.as_str())).await
        }
        Action::AddLinks { links, destination } => {
            crate::automation_links::add_links(context, links, *destination).await
        }
    }
}

async fn set_priority(
    context: &ActionContext,
    package_id: Option<PackageId>,
    priority: rd_core::DownloadPriority,
) -> anyhow::Result<()> {
    let Some(package_id) = package_id else {
        anyhow::bail!("this trigger names no package");
    };
    anyhow::ensure!(
        context.database.get_package(package_id).await?.is_some(),
        "package no longer exists"
    );
    context
        .database
        .update_packages(
            vec![package_id],
            rd_db::PackageChange {
                category: None,
                priority: Some(priority),
                name: None,
                password: None,
                postprocess_level: None,
                script: None,
            },
        )
        .await?;
    Ok(())
}

/// Pauses the whole queue as "pause all" does, until a `start_queue` action or the queue's own
/// resume ends it (RD-1240-30). A pause already in force keeps the files it holds and loses its
/// end, so it now lasts until the queue is started.
async fn pause_queue(context: &ActionContext) -> anyhow::Result<()> {
    let pause = context.scheduler.pause_queue_until_started().await?;
    tracing::info!(files = pause.files.len(), "an automation paused the queue");
    Ok(())
}

/// Ends a pause of the whole queue, as the queue's own resume does. A queue that is not paused
/// is already started, which is what the author asked for, so that is no failure.
async fn start_queue(context: &ActionContext) -> anyhow::Result<()> {
    if context.scheduler.queue_pause().await.is_some() {
        let resumed = context.scheduler.resume_queue().await?;
        tracing::info!(resumed, "an automation started the queue");
    }
    Ok(())
}

/// Unpacks the package's completed files, as the package menu's "Extract" does: the same
/// request, and the same refusal when nothing in the package has finished yet.
async fn extract(context: &ActionContext, package_id: Option<PackageId>) -> anyhow::Result<()> {
    let Some(package_id) = package_id else {
        anyhow::bail!("this trigger names no package");
    };
    let completed = context
        .database
        .downloads_for_package(package_id)
        .await?
        .iter()
        .any(|file| file.state == rd_core::DownloadState::Completed);
    anyhow::ensure!(completed, "the package has no completed files to extract");
    context
        .extraction
        .request(package_id, rd_extract::ExtractionTrigger::Manual)
        .await
}

async fn queue_action(
    context: &ActionContext,
    package_id: Option<PackageId>,
    pause: bool,
) -> anyhow::Result<()> {
    let Some(package_id) = package_id else {
        anyhow::bail!("this trigger names no package");
    };
    for file in context.database.downloads_for_package(package_id).await? {
        let result = if pause {
            context.scheduler.pause(file.id).await
        } else {
            context.scheduler.resume(file.id).await
        };
        // A file that cannot change state — already finished, already paused — is not a
        // failure of the automation; the action is about the package, not each row.
        if let Err(error) = result {
            tracing::debug!(%error, download = %file.id, "automation queue action skipped");
        }
    }
    Ok(())
}

async fn set_category(
    context: &ActionContext,
    package_id: Option<PackageId>,
    category_id: rd_core::CategoryId,
) -> anyhow::Result<()> {
    let Some(package_id) = package_id else {
        anyhow::bail!("this trigger names no package");
    };
    let Some(package) = context.database.get_package(package_id).await? else {
        anyhow::bail!("package no longer exists");
    };
    anyhow::ensure!(
        context
            .database
            .list_categories()
            .await?
            .iter()
            .any(|category| category.id == category_id),
        "category no longer exists"
    );
    // The same layout the enqueue path builds: every package keeps its own folder below the
    // category directory, so a moved package is indistinguishable from one created there.
    let root = crate::destination::resolve_destination(
        &context.database,
        &context.scheduler,
        Some(category_id),
    )
    .await?
    .unwrap_or_else(|| context.scheduler.downloads_directory().to_path_buf());
    let directory = rd_files::package_directory(&root, &package.name);
    context
        .database
        .update_packages(
            vec![package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: Some(category_id),
                    destinations: [(package_id, directory.to_string_lossy().into_owned())]
                        .into_iter()
                        .collect(),
                }),
                priority: None,
                name: None,
                password: None,
                postprocess_level: None,
                script: None,
            },
        )
        .await?;
    // The same two phases as the queue's category change: the row names the new folder, then
    // the data follows -- held back while the package is still post-processed (RD-1290-01).
    crate::destination::carry_over(&context.scheduler, &[package_id]).await;
    Ok(())
}

async fn script(
    context: &ActionContext,
    name: &str,
    package_id: Option<PackageId>,
    trigger: rd_automation::Trigger,
) -> anyhow::Result<()> {
    let mut about = rd_extract::StandaloneScript {
        kind: format!("automation:{}", trigger_slug(trigger)),
        ..rd_extract::StandaloneScript::default()
    };
    if let Some(package_id) = package_id
        && let Some(package) = context.database.get_package(package_id).await?
    {
        about.package_id = package.id.to_string();
        about.package_name = package.name.clone();
        about.final_dir = Some(std::path::PathBuf::from(&package.destination));
    }
    let ok = context.extraction.run_named_script(name, &about).await?;
    anyhow::ensure!(ok, "script reported failure");
    Ok(())
}

/// What a webhook or notify action is about: its package, its trigger and its delivery key.
struct About<'a> {
    package_id: Option<PackageId>,
    trigger: rd_automation::Trigger,
    delivery_key: &'a str,
}

/// Whether a webhook action can use a target of this kind: one that takes the event as it is.
/// A plugin destination and the browsers take a message, which is what a notify action has. The
/// same question when an automation is saved (`automation_input::validated`) and when it runs.
pub(crate) const fn takes_webhook(kind: rd_notify::TargetKind) -> bool {
    match kind {
        rd_notify::TargetKind::Webhook
        | rd_notify::TargetKind::Smtp
        | rd_notify::TargetKind::Apprise => true,
        rd_notify::TargetKind::Plugin | rd_notify::TargetKind::WebPush => false,
    }
}

async fn send(
    context: &ActionContext,
    target_id: rd_core::NotificationTargetId,
    about: &About<'_>,
    // The author's own text, for a `notify` action; a webhook sends the event alone.
    text: Option<&str>,
) -> anyhow::Result<()> {
    let package_id = about.package_id;
    let Some(target) = context
        .database
        .list_notification_targets()
        .await?
        .into_iter()
        .find(|target| target.id == target_id)
    else {
        anyhow::bail!("notification target no longer exists");
    };
    anyhow::ensure!(target.enabled, "notification target is disabled");
    // Refused when the automation was saved; the target may have changed its kind since.
    anyhow::ensure!(
        text.is_some() || takes_webhook(target.kind),
        "notification target {} takes no webhook; use a notify action",
        target.name
    );
    let package = match package_id {
        Some(package_id) => context.database.get_package(package_id).await?,
        None => None,
    };
    let name = match &package {
        Some(package) => Some(told_name(&context.database, package).await?),
        None => None,
    };
    // A media server scans the finished package's folder, as after a rule's `package_completed`.
    let folder = package
        .as_ref()
        .filter(|_| about.trigger == rd_automation::Trigger::PackageCompleted)
        .map(|package| package.destination.as_str())
        .filter(|folder| !folder.trim().is_empty());
    let language = crate::notify_service::notification_language(&context.database).await;
    let message = automation_message(about, text, name.as_deref(), language);
    // Only the secret this target owns is resolved, by the hub: an action names a target, never
    // a vault reference, so no spelling of an action reaches another target's credential.
    let attempt = context
        .notifications
        .send_now(&target, &message, folder, true)
        .await;
    anyhow::ensure!(
        attempt.ok,
        "{}",
        attempt
            .excerpt
            .unwrap_or_else(|| "the message was not delivered".to_owned())
    );
    Ok(())
}

/// The package's name as a destination is told it: the host when it is only a piece of the
/// address the package came from (RD-1650-28).
async fn told_name(
    database: &rd_db::Database,
    package: &rd_core::DownloadPackage,
) -> anyhow::Result<String> {
    let key = package.id.to_string();
    let names = database.address_names(std::slice::from_ref(&key)).await?;
    Ok(names
        .host_for(&key, &package.name)
        .unwrap_or(&package.name)
        .to_owned())
}

/// The message a webhook or notify action sends (RD-1240-28): labelled as an automation's,
/// not as a finished package, and keyed by its run and action, so a receiver can tell a retry
/// from a second message -- the key had been empty and the label `package_completed`.
fn automation_message(
    about: &About<'_>,
    text: Option<&str>,
    name: Option<&str>,
    language: rd_notify::NotificationLanguage,
) -> rd_notify::Message {
    let slug = trigger_slug(about.trigger);
    // The author's own text goes out as it was written; an address a package is named after is
    // said shortened like in every other notification (RD-1650-28).
    let short = name.and_then(|name| rd_core::shorten_addresses(name, None));
    let name = short.as_deref().or(name);
    let mut payload = serde_json::json!({
        "event": rd_notify::NotificationEvent::Automation,
        "trigger": slug,
        "package": name,
    });
    rd_notify::Subject {
        package_id: about.package_id,
        ..rd_notify::Subject::now()
    }
    .describe(&mut payload);
    if let Some(text) = text {
        payload["message"] = serde_json::Value::from(text.trim());
    }
    rd_notify::Message {
        title: rd_notify::Text::new("automation.title")
            .with("trigger", slug)
            .say(language),
        body: message_body(text, name, language),
        event: rd_notify::NotificationEvent::Automation,
        idempotency_key: about.delivery_key.to_owned(),
        payload,
    }
}

/// The text a webhook or notify action sends: the author's message when there is one, then
/// the package's name; a webhook without a package says so.
fn message_body(
    text: Option<&str>,
    package: Option<&str>,
    language: rd_notify::NotificationLanguage,
) -> String {
    match (text.map(str::trim), package) {
        (Some(text), Some(package)) => format!("{text}\n{package}"),
        (Some(text), None) => text.to_owned(),
        (None, Some(package)) => package.to_owned(),
        (None, None) => rd_notify::Text::new("automation.no_package").say(language),
    }
}

/// Stable slug of a trigger, for script environments and webhook payloads.
fn trigger_slug(trigger: rd_automation::Trigger) -> String {
    serde_json::to_string(&trigger)
        .unwrap_or_default()
        .trim_matches('"')
        .to_owned()
}

#[cfg(all(test, feature = "failpoints"))]
#[path = "automation_actions_crash_tests.rs"]
mod crash_tests;
#[cfg(test)]
#[path = "automation_actions_tests.rs"]
mod tests;
