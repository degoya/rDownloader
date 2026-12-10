use std::collections::HashSet;

use rd_core::{CaptureGameMode, GameModeAction, SignedDuration, Timestamp};

use super::{
    Guard, Held, Seen, Step, Trigger,
    detect::{parse_ps, windows_seen},
    trigger,
};

fn running(names: &[&str]) -> Seen {
    Seen {
        full_screen: false,
        processes: names.iter().map(|name| (*name).to_owned()).collect(),
    }
}

/// A full-screen program counts only while that trigger is on; a process by its bare name.
#[test]
fn the_desktop_triggers_what_the_settings_watch_for() {
    let mode = CaptureGameMode {
        processes: vec!["Game.exe".to_owned()],
        ..CaptureGameMode::default()
    };
    let full = Seen {
        full_screen: true,
        processes: HashSet::new(),
    };
    assert_eq!(trigger(&mode, &full), None, "full screen is not watched");
    assert_eq!(
        trigger(&mode, &running(&["explorer", "game"])),
        Some(Trigger::Process("Game.exe".to_owned()))
    );
    let both = CaptureGameMode {
        full_screen: true,
        ..mode
    };
    assert_eq!(trigger(&both, &full), Some(Trigger::FullScreen));
    assert_eq!(trigger(&both, &Seen::default()), None);
}

/// A hold while the game runs, renewed before it runs out, lifted once the game is over.
#[test]
fn the_agent_holds_renews_and_lifts_its_own_hold() {
    let now = Timestamp::now();
    let mut guard = Guard::default();
    assert_eq!(guard.step(false, GameModeAction::Pause, now), Step::Wait);

    let step = guard.step(true, GameModeAction::Pause, now);
    assert_eq!(step, Step::Hold { renews: None });
    let until = now + SignedDuration::from_mins(15);
    guard.held(step, Held::Until(until), GameModeAction::Pause);
    assert_eq!(
        guard.step(
            true,
            GameModeAction::Pause,
            now + SignedDuration::from_mins(1)
        ),
        Step::Wait,
        "plenty of time left"
    );
    let step = guard.step(
        true,
        GameModeAction::Pause,
        now + SignedDuration::from_mins(5),
    );
    assert_eq!(
        step,
        Step::Hold {
            renews: Some(until)
        },
        "renewed with ten minutes left"
    );
    let later = until + SignedDuration::from_mins(5);
    guard.held(step, Held::Until(later), GameModeAction::Pause);

    let step = guard.step(
        false,
        GameModeAction::Pause,
        now + SignedDuration::from_mins(6),
    );
    assert_eq!(step, Step::Release { until: later }, "the game is over");
    guard.released();
    assert_eq!(guard, Guard::Idle);
}

/// Switched off from the tray while the agent holds (RD-1240-23): the game still runs, but
/// nothing triggers any more, so the next step lifts the hold.
#[test]
fn switching_off_lifts_the_agents_hold_at_once() {
    let now = Timestamp::now();
    let mut mode = CaptureGameMode {
        full_screen: true,
        ..CaptureGameMode::default()
    };
    let full = Seen {
        full_screen: true,
        processes: HashSet::new(),
    };
    let mut guard = Guard::default();
    let step = guard.step(trigger(&mode, &full).is_some(), mode.action, now);
    assert_eq!(step, Step::Hold { renews: None });
    let until = now + SignedDuration::from_mins(15);
    guard.held(step, Held::Until(until), mode.action);

    mode.enabled = false;
    assert_eq!(
        trigger(&mode, &full),
        None,
        "switched off: nothing triggers"
    );
    assert_eq!(
        guard.step(
            trigger(&mode, &full).is_some(),
            mode.action,
            now + SignedDuration::from_secs(5)
        ),
        Step::Release { until },
        "lifted, not left to run out"
    );
}

/// Somebody else's pause is never taken over; asked again on the next look, so the game is
/// stepped aside for once theirs ends.
#[test]
fn somebody_elses_hold_is_waited_out() {
    let now = Timestamp::now();
    let mut guard = Guard::default();
    let step = guard.step(true, GameModeAction::Pause, now);
    guard.held(step, Held::Refused, GameModeAction::Pause);
    assert_eq!(guard, Guard::Idle);
    assert_eq!(
        guard.step(true, GameModeAction::Pause, now),
        Step::Hold { renews: None }
    );
}

/// The agent's pause, resumed by somebody while the game runs, stays resumed until the game is
/// over; the next game is stepped aside for again.
#[test]
fn a_hold_somebody_ended_stays_ended_while_the_game_runs() {
    let now = Timestamp::now();
    let until = now + SignedDuration::from_mins(15);
    let mut guard = Guard::Holding {
        until,
        action: GameModeAction::Pause,
    };
    let step = guard.step(
        true,
        GameModeAction::Pause,
        now + SignedDuration::from_mins(6),
    );
    guard.held(step, Held::Refused, GameModeAction::Pause);
    assert_eq!(guard, Guard::Yielded);
    assert_eq!(
        guard.step(
            true,
            GameModeAction::Pause,
            now + SignedDuration::from_mins(7)
        ),
        Step::Wait,
        "neither renewed nor lifted"
    );
    assert_eq!(
        guard.step(
            false,
            GameModeAction::Pause,
            now + SignedDuration::from_mins(8)
        ),
        Step::Wait
    );
    assert_eq!(guard, Guard::Idle, "the game is over");
    assert_eq!(
        guard.step(
            true,
            GameModeAction::Pause,
            now + SignedDuration::from_mins(9)
        ),
        Step::Hold { renews: None }
    );
}

/// The settings page switched from pausing to a profile while the agent held: the old hold is
/// lifted first, then the new one is set.
#[test]
fn a_changed_action_lifts_the_old_hold_first() {
    let now = Timestamp::now();
    let until = now + SignedDuration::from_mins(15);
    let mut guard = Guard::Holding {
        until,
        action: GameModeAction::Pause,
    };
    assert_eq!(
        guard.step(true, GameModeAction::Profile, now),
        Step::Release { until }
    );
    guard.released();
    assert_eq!(
        guard.step(true, GameModeAction::Profile, now),
        Step::Hold { renews: None }
    );
}

/// A failed call changes nothing: the step is made again on the next look.
#[test]
fn a_failed_call_is_made_again() {
    let now = Timestamp::now();
    let until = now + SignedDuration::from_mins(15);
    let mut guard = Guard::Holding {
        until,
        action: GameModeAction::Pause,
    };
    let release = guard.step(false, GameModeAction::Pause, now);
    assert_eq!(guard.step(false, GameModeAction::Pause, now), release);
}

/// A Windows look: the notification state, and the executables as a ToolHelp snapshot names them.
#[test]
fn a_windows_look_reads_the_state_and_the_executables() {
    let seen = windows_seen(
        3,
        [
            "[System Process]",
            "System",
            "explorer.exe",
            "cs2.exe",
            "Game.EXE",
        ]
        .into_iter(),
    );
    assert!(seen.full_screen, "Direct3D full screen");
    assert!(seen.processes.contains("cs2"), "without .exe");
    assert!(seen.processes.contains("game"), "compared lower case");
    assert!(seen.processes.contains("explorer"));
    for (state, full) in [
        (0, false),
        (1, false),
        (2, true),
        (3, true),
        (4, true),
        (5, false),
        (6, false),
        (7, false),
    ] {
        let seen = windows_seen(state, std::iter::empty());
        assert_eq!(seen.full_screen, full, "state {state}");
        assert!(seen.processes.is_empty());
    }
}

#[test]
fn the_macos_process_list_reads_as_bare_names() {
    let names = parse_ps(
        "/sbin/launchd\n/Applications/Steam.app/Contents/MacOS/steam_osx\n  \n/Applications/Game.app/Contents/MacOS/Game Engine\n",
    );
    assert!(names.contains("launchd"));
    assert!(names.contains("steam_osx"));
    assert!(names.contains("game engine"), "names may have spaces");
    assert_eq!(names.len(), 3);
}

/// The session's end lifts the agent's hold as "Quit" does: the same token stops the loop, and the
/// session's end comes back only once the release has gone out (RD-1560-41). Before, a Windows
/// sign-out ended the tray build without either, and the queue stayed paused for 15 minutes.
#[test]
fn the_session_end_lifts_the_game_mode_hold() {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    use axum::{Json, Router, routing::post};
    use rd_core::CaptureAgentSettings;
    use tokio_util::sync::CancellationToken;

    use super::{detect::Detector, watch_desktop};
    use crate::{client::CaptureClient, session_end};

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime for the agent's run");
    let (holds, releases) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (hold_count, release_count) = (holds.clone(), releases.clone());
    let until = Timestamp::now() + SignedDuration::from_mins(15);
    let router = Router::new()
        .route(
            "/api/v1/capture/game-mode/hold",
            post(move || {
                hold_count.fetch_add(1, Ordering::SeqCst);
                async move { Json(serde_json::json!({ "held": true, "until": until })) }
            }),
        )
        .route(
            "/api/v1/capture/game-mode/release",
            post(move || {
                release_count.fetch_add(1, Ordering::SeqCst);
                async move { Json(serde_json::json!({ "released": true })) }
            }),
        );
    // Held to the end: dropping the TestServer aborts it.
    let (_server, client) = runtime.block_on(async {
        let server = rd_testkit::serve(router).await;
        let client =
            CaptureClient::confirmed(rd_testkit::url(&server.url("/")), "token".to_owned())
                .expect("a client of the scripted service");
        (server, client)
    });
    let settings = CaptureAgentSettings {
        game_mode: CaptureGameMode {
            full_screen: true,
            ..CaptureGameMode::default()
        },
        ..CaptureAgentSettings::default()
    };
    // Held to the end: a closed channel would end the loop by itself.
    let (_settings, receiver) = tokio::sync::watch::channel(settings);
    let a_game = Seen {
        full_screen: true,
        processes: HashSet::new(),
    };
    let cancellation = CancellationToken::new();
    let (alive, run) = session_end::run_end();
    let token = cancellation.clone();
    runtime.spawn(async move {
        watch_desktop(client, token, receiver, Detector::seeing(a_game)).await;
        drop(alive);
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    while holds.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the game was never held for");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        releases.load(Ordering::SeqCst),
        0,
        "held while the game runs"
    );

    assert!(
        session_end::end_run(&cancellation, &run, Duration::from_secs(3)),
        "game mode stopped within the grace period"
    );
    assert_eq!(
        releases.load(Ordering::SeqCst),
        1,
        "the hold was lifted once"
    );
    assert_eq!(holds.load(Ordering::SeqCst), 1, "and not taken again");
}
