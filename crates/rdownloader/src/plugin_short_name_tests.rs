//! RD-1650-12: a start with two switched-on plugins of one short name runs the one that was
//! installed first and switches the other off; it never fails.

use clap::Parser;

use super::open_plugins;

const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
/// Installed first, and the larger id: the order of the ids must not decide.
const FIRST: &str = "019d0000-0000-7000-8000-0000001650f2";
const SECOND: &str = "019d0000-0000-7000-8000-0000001650f1";

fn package(id: &str, name: &str) -> Vec<u8> {
    let manifest = format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "{id}"
name = "{name}"
version = "1.0.0"
key_id = "dev"
public_key = "5C0fhOCoSaW9Ucdh1x3lUw05IX8YfNzJcgXkgnwjzeY="
max_concurrent_downloads = 1

[capabilities.net_http]
domains = ["short-name.test"]

[metadata]
description = "A hoster that shares its short name"
author = "rDownloader"

[provider]
slug = "short_name"
kind = "hoster"
credentials = "api_key"
"#
    );
    rd_plugin_host::package_plugin(manifest.as_bytes(), EMPTY_COMPONENT, &[], None)
        .expect("package")
}

/// The ids this start runs, and the ones the settings hold as switched off.
async fn start(
    directory: &std::path::Path,
    database: &rd_db::Database,
) -> (Vec<String>, Vec<String>) {
    let bundle = directory.join("bundle");
    std::fs::create_dir_all(&bundle).expect("bundle dir");
    let plugins = directory.join("plugins");
    let arguments: [&std::ffi::OsStr; 7] = [
        "rdownloader".as_ref(),
        "serve".as_ref(),
        "--plugin-development-mode".as_ref(),
        "--plugin-root".as_ref(),
        plugins.as_os_str(),
        "--bundled-plugins".as_ref(),
        bundle.as_os_str(),
    ];
    let cli = crate::Cli::try_parse_from(arguments).unwrap_or_else(|error| panic!("{error}"));
    let crate::Command::Serve(args) = cli.command else {
        panic!("serve");
    };
    let path = directory.join("boot.sqlite3");
    let (stored, _) = crate::load_stored_settings(database, &path)
        .await
        .expect("settings");
    let plugins = open_plugins(&args, database, &stored, directory)
        .await
        .expect("the start goes on");
    let running = plugins
        .verified_manifests()
        .await
        .expect("manifests")
        .into_iter()
        .map(|manifest| manifest.id.to_string())
        .collect();
    let (stored, _) = crate::load_stored_settings(database, &path)
        .await
        .expect("settings");
    (running, stored.disabled_plugins)
}

#[tokio::test]
async fn the_plugin_installed_first_keeps_a_shared_short_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("boot.sqlite3"))
        .await
        .expect("database");
    let installer = rd_plugin_host::PluginInstaller::new(
        directory.path().join("plugins"),
        rd_plugin_host::PluginVerifier::new(true),
    );
    for (id, name) in [(FIRST, "First"), (SECOND, "Second")] {
        installer
            .install_bytes(package(id, name))
            .await
            .expect("install");
        // The order is read from the file system, whose clock is coarser than two installs.
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    }

    let kept = (vec![FIRST.to_owned()], vec![SECOND.to_owned()]);
    assert_eq!(start(directory.path(), &database).await, kept);
    // The next start finds nothing left to settle.
    assert_eq!(start(directory.path(), &database).await, kept);

    // A person who wants the other one switches the first off; that choice is not touched.
    let mut settings: serde_json::Value = database
        .get_setting(rd_db::SERVICE_SETTINGS_KEY)
        .await
        .expect("settings")
        .unwrap_or_default();
    settings["disabled_plugins"] = serde_json::json!([FIRST]);
    database
        .set_setting(rd_db::SERVICE_SETTINGS_KEY.to_owned(), settings)
        .await
        .expect("settings");
    assert_eq!(
        start(directory.path(), &database).await,
        (vec![SECOND.to_owned()], vec![FIRST.to_owned()])
    );
}
