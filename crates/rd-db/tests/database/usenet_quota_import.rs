//! A settings import and the quota of a Usenet server (RD-1620-16).
//!
//! The import deleted every server and wrote the bundle's again, without the quota the bundle
//! did not carry: the limit was gone and with it what the block account had already delivered.

use rd_core::{Date, SignedDuration, Timestamp, UsenetQuotaAction, UsenetServerId};
use rd_db::{
    ConfigReplacement, Database, NewUsenetServer, ReplacementUsenetServer, UsenetQuotaInput,
};

use crate::fixtures::open;

async fn server(database: &Database, name: &str) -> UsenetServerId {
    database
        .create_usenet_server(NewUsenetServer {
            name: name.to_owned(),
            host: "news.example.test".to_owned(),
            port: 563,
            tls: true,
            username: None,
            password_ref: None,
            proxy_profile_id: None,
            priority: 5,
            max_connections: 8,
            enabled: true,
        })
        .await
        .expect("server")
        .id
}

fn limit(limit_bytes: Option<u64>) -> UsenetQuotaInput {
    UsenetQuotaInput {
        limit_bytes,
        action: UsenetQuotaAction::Pause,
        reset_on: None,
        reset_usage: false,
    }
}

fn named(
    id: UsenetServerId,
    name: &str,
    quota: Option<UsenetQuotaInput>,
) -> ReplacementUsenetServer {
    ReplacementUsenetServer {
        id,
        name: name.to_owned(),
        host: "news.example.test".to_owned(),
        port: 563,
        tls: true,
        username: None,
        password_ref: None,
        proxy_profile_id: None,
        priority: 5,
        max_connections: 8,
        enabled: true,
        quota,
    }
}

async fn import(database: &Database, servers: Vec<ReplacementUsenetServer>) {
    database
        .replace_config(ConfigReplacement {
            usenet_servers: servers,
            ..ConfigReplacement::default()
        })
        .await
        .expect("import");
}

/// `(limit, used, reached)` of the server's quota, and everything it ever delivered.
async fn counted(database: &Database, id: UsenetServerId) -> (Option<(u64, u64, bool)>, u64) {
    let traffic = database
        .list_usenet_server_traffic(Timestamp::now().date())
        .await
        .expect("traffic")
        .into_iter()
        .find(|traffic| traffic.server_id == id)
        .expect("server");
    (
        traffic
            .quota
            .map(|quota| (quota.limit_bytes, quota.used_bytes, quota.is_reached())),
        traffic.total,
    )
}

#[tokio::test]
async fn an_import_without_quotas_leaves_the_quota_of_a_server_it_names() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;
    let id = server(&database, "block").await;
    database
        .set_usenet_quota(id, limit(Some(1_000)))
        .await
        .expect("quota");
    database
        .record_usenet_traffic(vec![(id, 1_200)])
        .await
        .expect("traffic");

    import(&database, vec![named(id, "renamed", None)]).await;

    assert_eq!(
        counted(&database, id).await,
        (Some((1_000, 1_200, true)), 1_200)
    );
    assert_eq!(
        database.list_usenet_servers().await.expect("servers")[0].name,
        "renamed",
        "the bundle's values win"
    );
}

#[tokio::test]
async fn an_import_sets_the_quota_it_carries_and_keeps_what_is_used_of_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;
    let raised = server(&database, "raised").await;
    let removed = server(&database, "removed").await;
    let dropped = server(&database, "dropped").await;
    for id in [raised, removed, dropped] {
        database
            .set_usenet_quota(id, limit(Some(1_000)))
            .await
            .expect("quota");
    }
    database
        .record_usenet_traffic(vec![(raised, 1_200), (removed, 300), (dropped, 50)])
        .await
        .expect("traffic");
    let new = UsenetServerId::new();
    let day = Date::from_jiff((Timestamp::now() + SignedDuration::from_hours(24 * 30)).date());

    import(
        &database,
        vec![
            // Two servers trading names is no conflict.
            named(raised, "removed", Some(limit(Some(5_000)))),
            named(removed, "raised", Some(limit(None))),
            named(
                new,
                "new",
                Some(UsenetQuotaInput {
                    reset_on: Some(day),
                    ..limit(Some(700))
                }),
            ),
        ],
    )
    .await;

    assert_eq!(
        counted(&database, raised).await,
        (Some((5_000, 1_200, false)), 1_200),
        "a raised limit gives the server back"
    );
    assert_eq!(counted(&database, removed).await, (None, 300));
    assert_eq!(counted(&database, new).await, (Some((700, 0, false)), 0));
    let servers = database.list_usenet_servers().await.expect("servers");
    assert_eq!(servers.len(), 3);
    let quota = servers
        .into_iter()
        .find(|server| server.id == new)
        .and_then(|server| server.quota)
        .expect("quota");
    assert_eq!(quota.action, UsenetQuotaAction::Pause);
    assert_eq!(quota.reset_on, Some(day));
}
