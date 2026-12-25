//! The text of the unit `install` writes (RD-1650-07). What systemd accepts was read off
//! `systemd-analyze --user verify`: only `ExecStart=` takes quotes, a quoted
//! `WorkingDirectory=` or `StandardOutput=` is no path, and a program's own path holds no quote
//! and no backslash. `tests/own-autostart-systemd.sh` starts such a unit under a real systemd.

use std::path::PathBuf;

use super::{Entry, Registration, Switch, Target, entry_in, render_unit, unit_name};

fn registration(target: Target, root: &str) -> Registration {
    let root = PathBuf::from(root);
    Registration {
        target,
        executable: root.join(target.slug()),
        working_directory: root.clone(),
        log_directory: root.join("logs"),
    }
}

fn unit(target: Target, root: &str) -> String {
    render_unit(&registration(target, root)).expect("a valid unit")
}

/// The lines of `unit` below `[section]`.
fn section<'a>(unit: &'a str, section: &str) -> Vec<&'a str> {
    unit.lines()
        .skip_while(|line| *line != format!("[{section}]"))
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.is_empty())
        .collect()
}

/// The service asks for its restart with this one exit code; a crash and an ordinary end leave
/// it off, and so does `systemctl --user stop`, which systemd never answers with a restart.
#[test]
fn the_service_is_started_again_on_its_restart_code_only() {
    let unit = unit(Target::Server, "/opt/rdownloader");
    let service = section(&unit, "Service");
    assert!(service.contains(&"RestartForceExitStatus=75"), "{unit}");
    assert!(service.contains(&"Restart=no"), "{unit}");
    assert!(service.contains(&"RestartSec=5"), "{unit}");
    // Helpers end with the service: the updater leaves the unit instead.
    assert!(!unit.contains("KillMode"), "{unit}");
}

/// A program that ends with that code at every start is given up on. The limit counts only
/// where it can be reached: ten starts five seconds apart take less than its window.
#[test]
fn restarts_in_a_loop_are_bounded() {
    let unit = unit(Target::Server, "/opt/rdownloader");
    let head = section(&unit, "Unit");
    assert!(head.contains(&"StartLimitIntervalSec=300"), "{unit}");
    assert!(head.contains(&"StartLimitBurst=10"), "{unit}");
}

/// The agent continues as its new version in the same process and never asks for a restart.
#[test]
fn the_agent_is_not_started_again() {
    let unit = unit(Target::Capture, "/opt/rdownloader");
    assert!(unit.contains("\nRestart=no\n"), "{unit}");
    assert!(!unit.contains("RestartForceExitStatus"), "{unit}");
    assert!(
        unit.contains("\nWantedBy=graphical-session.target\n"),
        "{unit}"
    );
}

#[test]
fn only_the_command_line_is_quoted() {
    let unit = unit(Target::Server, "/home/me/Portable 100%");
    let service = section(&unit, "Service");
    for line in [
        "WorkingDirectory=/home/me/Portable 100%%",
        "ExecStart=\"/home/me/Portable 100%%/rdownloader\" serve",
        "StandardOutput=append:/home/me/Portable 100%%/logs/rdownloader.log",
        "StandardError=append:/home/me/Portable 100%%/logs/rdownloader.err.log",
    ] {
        assert!(service.contains(&line), "no {line} in {unit}");
    }
}

/// systemd takes neither a quote nor a backslash in the path of the program itself, so a shell
/// gets the path as an argument and becomes the program.
#[test]
fn a_path_systemd_does_not_start_goes_through_a_shell() {
    let unit = unit(Target::Capture, r#"/home/O'Reilly/a\b"c $HOME"#);
    let service = section(&unit, "Service");
    for line in [
        r#"WorkingDirectory=/home/O'Reilly/a\b"c $HOME"#,
        r#"ExecStart=:/bin/sh -c "exec \"$0\" \"$@\"" "/home/O'Reilly/a\\b\"c $HOME/rdownloader-capture" run"#,
        r#"StandardOutput=append:/home/O'Reilly/a\b"c $HOME/logs/rdownloader-capture.log"#,
    ] {
        assert!(service.contains(&line), "no {line} in {unit}");
    }
}

/// What a line of a unit cannot say is refused, not written as something else.
#[test]
fn a_path_no_unit_can_name_is_refused() {
    for root in ["/opt/a\nb", "/opt/a\tb", "/opt/a ", "/opt/a\\"] {
        assert!(
            render_unit(&registration(Target::Server, root)).is_err(),
            "accepted {root:?}"
        );
    }
}

/// The entry is read back out of the unit that is written: enabled with its link, its program as
/// it is on the disk. The folder is the test's own; no systemd is asked.
#[test]
fn the_written_unit_names_its_program_and_its_link_switches_it_on() {
    for target in [Target::Server, Target::Capture] {
        for root in [
            "/opt/rdownloader",
            "/home/me/Portable 100%",
            r#"/home/O'Reilly/a\b"c $HOME"#,
        ] {
            let directory = tempfile::tempdir().expect("temporary directory");
            assert_eq!(entry_in(directory.path(), target), None);
            let file = directory.path().join(unit_name(target));
            std::fs::write(&file, unit(target, root)).expect("write the unit");
            let entry = |switch| Entry {
                program: Some(PathBuf::from(root).join(target.slug())),
                switch,
            };
            assert_eq!(entry_in(directory.path(), target), Some(entry(Switch::Off)));
            let wants = directory
                .path()
                .join(format!("{}.wants", target.wanted_by()));
            std::fs::create_dir(&wants).expect("the target's folder");
            std::os::unix::fs::symlink(&file, wants.join(unit_name(target))).expect("enable");
            assert_eq!(entry_in(directory.path(), target), Some(entry(Switch::On)));
        }
    }
}
