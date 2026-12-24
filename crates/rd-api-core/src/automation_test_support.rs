//! What the automation engine's tests share: the context its actions reach.

use std::time::Duration;

use crate::automation_actions::ActionContext;

/// What the actions may reach; nothing here dispatches a download.
pub(crate) async fn context(
    database: &rd_db::Database,
    directory: &std::path::Path,
) -> ActionContext {
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let scheduler = rd_scheduler::SchedulerHandle::start(
        database.clone(),
        rd_scheduler::SchedulerConfig::for_directory(directory.join("downloads")),
        secrets.clone(),
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    let extraction = rd_extract::ExtractionService::start(
        database.clone(),
        rd_extract::ExtractionConfig {
            default_passwords_file: directory.join("passwords.txt"),
            rar_timeout: Duration::from_secs(5),
            default_scripts_directory: directory.join("scripts"),
            hold: rd_core::PostprocessHold::new(),
            quiet_hold: rd_core::PostprocessHold::new(),
            upload_limit: None,
        },
    );
    // Without its loops: an action sends through it, nothing here queues a delivery.
    let notifications = crate::notify_service::NotificationService::idle(
        database.clone(),
        secrets,
        rd_power::PowerService::default(),
        scheduler.bandwidth(),
        rd_plugin_host::PluginInstaller::new(
            directory.join("plugins"),
            rd_plugin_host::PluginVerifier::new(true),
        ),
        scheduler.plugin_host(),
    );
    ActionContext {
        database: database.clone(),
        notifications,
        scheduler,
        extraction,
        links: None,
    }
}
