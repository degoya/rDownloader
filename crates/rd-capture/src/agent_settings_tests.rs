//! The settings poll's rules: the cache beside `capture.json`, and a switch made here against
//! the readings that cross it (RD-1180-01, RD-1240-23, RD-1560-23).

use rd_core::CaptureAgentSettings;

use super::{Call, Follower, Reading, load_cached, store_cached};

fn paused(value: bool) -> CaptureAgentSettings {
    CaptureAgentSettings {
        clipboard_paused: value,
        ..CaptureAgentSettings::default()
    }
}

/// The pause holds over a restart of the agent, also when the service is not answering yet
/// at the moment it starts (RD-1180-01).
#[test]
fn the_pause_survives_a_restart_of_the_agent() {
    let directory =
        std::env::temp_dir().join(format!("rd-capture-agent-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    assert_eq!(
        load_cached(Some(&directory)),
        CaptureAgentSettings::default(),
        "nothing stored yet: watching, the default shortcuts"
    );
    // The directory does not exist before the first pairing wrote it; storing creates it.
    store_cached(Some(&directory), &paused(true));
    assert!(load_cached(Some(&directory)).clipboard_paused);
    assert!(
        !directory.join("agent-settings.json.tmp").exists(),
        "the copy is replaced as a whole"
    );

    std::fs::write(directory.join("agent-settings.json"), b"{ truncated").expect("write");
    assert_eq!(
        load_cached(Some(&directory)),
        CaptureAgentSettings::default(),
        "a copy that does not read is the defaults, not a failed start"
    );
    assert_eq!(load_cached(None), CaptureAgentSettings::default());
    std::fs::remove_dir_all(&directory).expect("clean up");
}

/// The tray's switch is in force at once and is not switched back by a poll that the service
/// answered before it had the switch.
#[test]
fn a_switch_made_here_is_not_undone_by_the_next_reading() {
    let mut follower = Follower::default();
    assert_eq!(follower.next_call(), Call::Read);
    let held = follower.toggle_clipboard(&paused(false));
    assert!(held.clipboard_paused, "in force at once");
    assert_eq!(
        follower.next_call(),
        Call::SendClipboard(true),
        "sent before anything is read"
    );

    // A reading that crossed the switch on its way still says "watching".
    let crossed = follower.answered(Call::Read, paused(false));
    assert!(
        crossed.clipboard_paused,
        "a reading does not switch it back"
    );
    assert_eq!(follower.next_call(), Call::SendClipboard(true));

    // The service took it.
    let taken = follower.answered(Call::SendClipboard(true), paused(true));
    assert!(taken.clipboard_paused);
    assert_eq!(follower.next_call(), Call::Read);

    // From now on the service decides again: the settings page resumed it.
    let resumed = follower.answered(Call::Read, paused(false));
    assert!(!resumed.clipboard_paused);
}

/// RD-1560-23: the summary poll reads beside the switch, on a task of its own. A reading it
/// asked for before the service answered the switch may not know it yet and is passed over;
/// the next one is the service's again.
#[test]
fn a_summary_reading_older_than_the_answered_switch_is_passed_over() {
    let reading = |settings, asked_at| Reading { settings, asked_at };
    let mut follower = Follower::default();
    let before = std::time::Instant::now();
    assert_eq!(
        follower.read(reading(paused(true), before)),
        Some(paused(true)),
        "no switch yet: the service decides"
    );
    follower.toggle_clipboard(&paused(true));
    let crossed = follower.read(reading(paused(true), before));
    assert_eq!(
        crossed.map(|held| held.clipboard_paused),
        Some(false),
        "a reading does not switch a waiting switch back"
    );
    follower.answered(Call::SendClipboard(false), paused(false));
    assert_eq!(follower.next_call(), Call::Read);
    assert_eq!(
        follower.read(reading(paused(true), before)),
        None,
        "asked before the answer: it may show the old state"
    );
    let after = std::time::Instant::now();
    assert_eq!(
        follower.read(reading(paused(true), after)),
        Some(paused(true)),
        "the settings page paused it again since"
    );
}

#[test]
fn a_second_switch_while_the_first_is_on_its_way_is_sent_next() {
    let mut follower = Follower::default();
    let first = follower.toggle_clipboard(&paused(false));
    let second = follower.toggle_clipboard(&first);
    assert!(!second.clipboard_paused);
    // The answer to the first send arrives after the second switch.
    let answer = follower.answered(Call::SendClipboard(true), paused(true));
    assert!(!answer.clipboard_paused, "the newer switch holds");
    assert_eq!(follower.next_call(), Call::SendClipboard(false));
}

fn game_mode(enabled: bool) -> CaptureAgentSettings {
    let mut settings = CaptureAgentSettings::default();
    settings.game_mode.processes = vec!["game.exe".to_owned()];
    settings.game_mode.enabled = enabled;
    settings
}

/// The tray's "Pause while gaming" (RD-1240-23) follows the same rule as the clipboard pause,
/// and the clipboard switch waiting beside it goes out first without losing it.
#[test]
fn the_game_mode_switch_holds_until_the_service_has_it() {
    let mut follower = Follower::default();
    let off = follower.toggle_game_mode(&game_mode(true));
    assert!(!off.game_mode.enabled, "in force at once");
    assert_eq!(off.game_mode.processes, ["game.exe"], "the programs stay");
    let both = follower.toggle_clipboard(&off);
    assert_eq!(follower.next_call(), Call::SendClipboard(true));

    let mut answer = game_mode(true);
    answer.clipboard_paused = true;
    let held = follower.answered(Call::SendClipboard(true), answer);
    assert_eq!(
        held, both,
        "the clipboard answer does not switch game mode back on"
    );
    assert_eq!(follower.next_call(), Call::SendGameMode(false));

    let crossed = follower.answered(Call::Read, game_mode(true));
    assert!(
        !crossed.game_mode.enabled,
        "a reading does not switch it back"
    );
    let taken = follower.answered(Call::SendGameMode(false), game_mode(false));
    assert!(!taken.game_mode.enabled);
    assert_eq!(follower.next_call(), Call::Read);
}

/// An agent paired without queue control may not switch game mode: the refusal ends the
/// wait, and the next reading shows the service's state again.
#[test]
fn a_refused_switch_is_not_sent_again() {
    let mut follower = Follower::default();
    follower.toggle_game_mode(&game_mode(true));
    follower.refused(Call::SendGameMode(false));
    assert_eq!(follower.next_call(), Call::Read);
    let read = follower.answered(Call::Read, game_mode(true));
    assert!(read.game_mode.enabled, "the service's state again");
}

#[test]
fn only_a_forbidden_answer_turns_a_switch_down() {
    let refusal = |status| {
        anyhow::Error::from(crate::client::ServiceRefusal::new(
            "game mode switch",
            status,
            r#"{"code":"auth.scope_insufficient"}"#,
        ))
    };
    assert!(super::turned_down(&refusal(reqwest::StatusCode::FORBIDDEN)));
    assert!(!super::turned_down(&refusal(
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    )));
    assert!(!super::turned_down(&anyhow::anyhow!("connection refused")));
}

/// A stand-in service: the health answer of the real one, `{}` to everything else, and the head
/// of every request it was sent.
async fn stand_in() -> (url::Url, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("the bound address");
    let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&heads);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                }
            }
            let head = String::from_utf8_lossy(&buffer).into_owned();
            let body = if head.starts_with("GET /api/v1/health ") {
                r#"{"status":"ok","version":"1.20.0","service":"rDownloader"}"#
            } else {
                "{}"
            };
            seen.lock().expect("record").push(head);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    let service = format!("http://{address}/")
        .parse()
        .expect("a service address");
    (service, heads)
}

fn asked_for_settings(heads: &std::sync::Mutex<Vec<String>>) -> bool {
    heads
        .lock()
        .expect("read")
        .iter()
        .any(|head| head.starts_with("GET /api/v1/capture/agent-settings "))
}

/// RD-1560-23: with the tray's summary poll reading the settings, the follower asks the service
/// nothing of its own -- the agent's third request every five seconds is gone. Once the hand-over
/// ends it reads on its own route again.
#[tokio::test]
async fn with_the_summary_reading_the_follower_asks_the_service_nothing() {
    let (service, heads) = stand_in().await;
    let client =
        crate::client::CaptureClient::new(service, "capture-token".to_owned()).expect("a client");
    let (settings, mut held) = tokio::sync::watch::channel(CaptureAgentSettings::default());
    let (_requests, requests) = tokio::sync::mpsc::unbounded_channel();
    let (readings, handed) = tokio::sync::mpsc::unbounded_channel();
    let cancellation = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn(super::follow(
        client,
        cancellation.clone(),
        settings,
        requests,
        None,
        Some(handed),
    ));
    readings
        .send(Reading {
            settings: paused(true),
            asked_at: std::time::Instant::now(),
        })
        .expect("hand a reading on");
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        held.wait_for(|held| held.clipboard_paused),
    )
    .await
    .expect("the reading was taken")
    .expect("the follower runs");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        heads.lock().expect("read").is_empty(),
        "the follower asked the service beside the summary: {:?}",
        heads.lock()
    );

    drop(readings);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !asked_for_settings(&heads) {
        assert!(
            std::time::Instant::now() < deadline,
            "the follower never read on its own: {:?}",
            heads.lock()
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    cancellation.cancel();
    task.await.expect("the follower ends with the agent");
}
