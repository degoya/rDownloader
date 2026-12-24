//! RD-1650-08 for the notification targets, one test per kind: what counts as the address is the
//! mail server, the plugin and the server written into its address, and for every kind the kind
//! itself. An apprise address is the secret, and a webhook's secret only signs.

use serde_json::json;

use super::{
    created,
    destinations::{SECRET, asks_again, row, saved, with},
};
use crate::common;

const LIST: &str = "/api/v1/notifications/targets";

#[tokio::test]
async fn a_moved_mail_server_asks_for_its_password_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let config = json!({ "from": "rd@example.org", "to": ["me@example.org"], "username": "rd" });
    let entered = json!({
        "name": "Mail", "kind": "smtp", "endpoint": "mail-a.example", "config": config,
        "secret": SECRET,
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(&entered, json!({ "secret": null }));

    for moved in [
        json!({ "endpoint": "mail-b.example" }),
        json!({ "config": with(&config, json!({ "port": 2525 })) }),
        json!({ "config": with(&config, json!({ "tls": "none" })) }),
        // The same port under another encryption is another way to the server.
        json!({ "config": with(&config, json!({ "tls": "none", "port": 587 })) }),
        json!({ "kind": "apprise" }),
        json!({ "kind": "webhook", "endpoint": "https://mail-a.example/" }),
    ] {
        asks_again(router, &uri, with(&kept, moved), "secret").await;
    }

    // The same server with its default port written out, and another recipient.
    let same = with(
        &config,
        json!({ "to": ["you@example.org"], "tls": "starttls", "port": 587 }),
    );
    let same = json!({ "endpoint": "Mail-A.example.", "config": same });
    saved(router, &uri, with(&kept, same), "has_secret", true).await;
    let moved = json!({ "endpoint": "mail-b.example", "secret": SECRET });
    saved(router, &uri, with(&kept, moved), "has_secret", true).await;
    let cleared = json!({ "endpoint": "mail-c.example", "clear_secret": true });
    saved(router, &uri, with(&kept, cleared), "has_secret", false).await;
}

/// The apprise address is the secret itself; what the target shows is a label.
#[tokio::test]
async fn an_apprise_address_stays_until_the_kind_changes() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "name": "Phone", "kind": "apprise", "endpoint": "tgram", "secret": "tgram://token/42",
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(&entered, json!({ "secret": null }));

    let mail = json!({ "kind": "smtp", "endpoint": "mail-a.example" });
    asks_again(router, &uri, with(&kept, mail), "secret").await;
    let label = with(&kept, json!({ "endpoint": "telegram" }));
    saved(router, &uri, label, "has_secret", true).await;
    // Browser push has no secret, so the stored one goes with the kind.
    let push = with(&kept, json!({ "kind": "web_push", "endpoint": "" }));
    saved(router, &uri, push, "has_secret", false).await;
}

/// The signing secret never leaves with a request, only the signature does.
#[tokio::test]
async fn a_moved_webhook_keeps_its_signing_secret() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "name": "Hook", "kind": "webhook", "endpoint": "https://hooks-a.example/x",
        "secret": SECRET,
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(&entered, json!({ "secret": null }));

    let moved = with(&kept, json!({ "endpoint": "https://hooks-b.example/y" }));
    saved(router, &uri, moved, "has_secret", true).await;
    let mail = json!({ "kind": "smtp", "endpoint": "hooks-a.example" });
    asks_again(router, &uri, with(&kept, mail), "secret").await;
}

/// A plugin's address is the server written into it; a bare topic goes to the plugin's own
/// service, so another topic is the same address.
#[tokio::test]
async fn a_moved_plugin_destination_asks_for_its_token_again_on_real_components() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let plugin = crate::plugin_lazy_executions::install_starved(&harness, "ntfy-notifier").await;
    let entered = json!({
        "name": "Topic", "kind": "plugin", "endpoint": "downloads",
        "config": { "plugin_id": plugin }, "secret": SECRET,
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(&entered, json!({ "secret": null }));

    let other_topic = with(&kept, json!({ "endpoint": "films" }));
    saved(router, &uri, other_topic, "has_secret", true).await;
    let own_server = json!({ "endpoint": "https://ntfy-a.example/films" });
    asks_again(router, &uri, with(&kept, own_server.clone()), "secret").await;
    let typed = with(&with(&kept, own_server), json!({ "secret": SECRET }));
    saved(router, &uri, typed, "has_secret", true).await;

    let same = with(
        &kept,
        json!({ "endpoint": "https://NTFY-A.example:443/series" }),
    );
    saved(router, &uri, same, "has_secret", true).await;
    for moved in [
        "https://ntfy-b.example/series",
        "https://ntfy-a.example:8443/series",
        "films",
    ] {
        asks_again(
            router,
            &uri,
            with(&kept, json!({ "endpoint": moved })),
            "secret",
        )
        .await;
    }
}
