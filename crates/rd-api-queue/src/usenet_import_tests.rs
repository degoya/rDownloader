//! What a server of the file becomes here (RD-1590-02): ranks, duplicates, names, connections.

use rd_api_core::foreign_config::ForeignServer;
use rd_secrets::SecretString;

use super::{
    HINT_CONNECTIONS_CAPPED, HINT_CONNECTIONS_OFF, HINT_RENAMED, UsenetImportStatus, candidates,
};

const CANARY: &str = "canary-Zx81-never-shown";

fn server(key: &str, host: &str, rank: i64) -> ForeignServer {
    ForeignServer {
        key: key.to_owned(),
        name: key.to_owned(),
        host: host.to_owned(),
        port: 563,
        tls: true,
        username: Some("user".to_owned()),
        password: Some(SecretString::from(CANARY.to_owned())),
        connections: 8,
        rank,
        enabled: true,
        quota_bytes: None,
        hints: Vec::new(),
        ignored: Vec::new(),
        refusal: None,
    }
}

fn existing(name: &str, host: &str) -> rd_core::UsenetServer {
    rd_core::UsenetServer {
        id: rd_core::UsenetServerId::new(),
        name: name.to_owned(),
        host: host.to_owned(),
        port: 563,
        tls: true,
        username: Some("user".to_owned()),
        has_password: true,
        proxy_profile_id: None,
        priority: 10,
        max_connections: 8,
        enabled: true,
        quota: None,
        busy_connections: 0,
    }
}

/// SABnzbd's priorities 5, 0, 5, 99 and NZBGet's levels alike: lower first, ties in file order,
/// compacted to 0, 1, 2 …
#[test]
fn the_ranks_are_kept_and_compacted() {
    let servers = [
        server("a", "a.example", 5),
        server("b", "b.example", 0),
        server("c", "c.example", 5),
        server("d", "d.example", 99),
    ];
    let priorities: Vec<i32> = candidates(&servers, &[])
        .iter()
        .map(|candidate| candidate.priority)
        .collect();
    assert_eq!(priorities, [1, 0, 2, 3]);
}

/// The same host (in any case), port and user is a duplicate; another user on the same host is not.
#[test]
fn a_server_here_already_is_marked_and_not_ticked() {
    let here = existing("Mine", "news.example.org");
    let mut other_user = server("other", "news.example.org", 0);
    other_user.username = Some("someone".to_owned());
    let servers = [server("same", "NEWS.example.org", 0), other_user];
    let previews = candidates(&servers, std::slice::from_ref(&here));
    assert_eq!(previews[0].status, UsenetImportStatus::Exists);
    assert_eq!(previews[0].existing_id, Some(here.id));
    assert!(!previews[0].selected);
    assert_eq!(previews[1].status, UsenetImportStatus::Ready);
    assert!(previews[1].selected);
}

#[test]
fn a_taken_name_is_numbered() {
    let mut first = server("x", "x.example", 0);
    first.name = "Mine".to_owned();
    let mut second = server("y", "y.example", 1);
    second.name = "mine".to_owned();
    let previews = candidates(&[first, second], &[existing("Mine", "other.example")]);
    assert_eq!(previews[0].name, "Mine (2)");
    assert_eq!(previews[1].name, "mine (3)");
    assert!(previews[0].hints.iter().any(|hint| hint == HINT_RENAMED));
}

/// `0` connections is "off" in both programs: taken over switched off, with one connection.
#[test]
fn zero_connections_is_off_and_too_many_are_capped() {
    let mut off = server("off", "off.example", 0);
    off.connections = 0;
    let mut many = server("many", "many.example", 1);
    many.connections = 500;
    let previews = candidates(&[off, many], &[]);
    assert!(!previews[0].enabled);
    assert_eq!(previews[0].max_connections, 1);
    assert!(!previews[0].selected);
    assert!(
        previews[0]
            .hints
            .iter()
            .any(|hint| hint == HINT_CONNECTIONS_OFF)
    );
    assert_eq!(previews[1].max_connections, 32);
    assert!(
        previews[1]
            .hints
            .iter()
            .any(|hint| hint == HINT_CONNECTIONS_CAPPED)
    );
}

#[test]
fn incomplete_and_refused_servers_are_not_ticked() {
    let mut no_host = server("nohost", "", 0);
    no_host.password = None;
    no_host.username = None;
    let mut undecodable = server("bad", "bad.example", 1);
    undecodable.password = None;
    undecodable.refusal = Some("usenet_import.password_undecodable");
    let mut half = server("half", "half.example", 2);
    half.password = None;
    let previews = candidates(&[no_host, undecodable, half], &[]);
    assert_eq!(previews[0].status, UsenetImportStatus::Incomplete);
    assert_eq!(previews[1].status, UsenetImportStatus::Refused);
    assert_eq!(
        previews[1].reason.as_deref(),
        Some("usenet_import.password_undecodable")
    );
    assert_eq!(
        previews[2].reason.as_deref(),
        Some("usenet.credentials_incomplete")
    );
    assert!(previews.iter().all(|preview| !preview.selected));
}

/// The preview says whether there is a password, never which.
#[test]
fn the_preview_never_carries_the_password() {
    let previews = candidates(&[server("a", "a.example", 0)], &[]);
    assert!(previews[0].has_password);
    let answer = serde_json::to_string(&previews).expect("serialise");
    assert!(!answer.contains(CANARY), "{answer}");
}
