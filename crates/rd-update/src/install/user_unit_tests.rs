//! RD-1650-07: which process runs as a user unit, what systemd answers about one, and how the
//! updater is started beside it -- with stand-ins for `systemd-run` and `systemctl` in a folder
//! of the test's own, never the machine's.

use std::ffi::OsString;

use super::{EXEC_PID_ENV, UnitState, UserUnit};

const OWN: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/rdownloader.service\n";

fn read(exec_pid: Option<&str>, cgroup: &str) -> Option<UserUnit> {
    UserUnit::read(
        |name| {
            assert_eq!(name, EXEC_PID_ENV);
            exec_pid.map(OsString::from)
        },
        4711,
        cgroup,
    )
}

#[test]
fn the_main_process_of_a_user_unit_knows_its_unit() {
    let expected = UserUnit::named("rdownloader.service");
    assert!(expected.is_some());
    assert_eq!(read(Some("4711"), OWN), expected);
    // Both hierarchies: the second one empty, the unit in systemd's own.
    let hybrid = format!("5:memory:/x\n1:name=systemd:{}0::/\n", &OWN[3..]);
    assert_eq!(read(Some("4711"), &hybrid), expected);
}

/// A child of a unit inherits its variables, a terminal's shell those of the desktop's; neither
/// is the program systemd started, and neither is a program without systemd.
#[test]
fn every_other_process_is_a_plain_one() {
    assert_eq!(read(None, OWN), None);
    assert_eq!(read(Some(""), OWN), None);
    assert_eq!(read(Some("4710"), OWN), None);
    for cgroup in [
        "",
        "0::/\n",
        // The system's service manager, which a user does not start units of.
        "0::/system.slice/rdownloader.service\n",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/run-r1.scope\n",
        "0::/user.slice/user-1000.slice/session-3.scope\n",
    ] {
        assert_eq!(read(Some("4711"), cgroup), None, "{cgroup}");
    }
}

/// The name goes to `systemctl` as an argument.
#[test]
fn only_a_plain_unit_name_is_taken() {
    for name in ["rdownloader.service", "rd@one.service", r"a\x2db.service"] {
        assert!(UserUnit::named(name).is_some(), "{name}");
    }
    for name in [
        "",
        ".service",
        "--now.service",
        "rdownloader",
        "rdownloader.scope",
        "a b.service",
        "rd*.service",
        "../a.service",
    ] {
        assert!(UserUnit::named(name).is_none(), "{name}");
    }
}

#[test]
fn the_state_says_whether_the_program_ended() {
    let state = |text: &str| UnitState::parse(text);
    let runs = state("MainPID=42\nActiveState=active\nSubState=running\n");
    assert_eq!((runs.main_pid, runs.ended()), (42, None));
    for text in [
        "MainPID=0\nActiveState=failed\nSubState=failed\n",
        "MainPID=0\nActiveState=inactive\nSubState=dead\n",
        "MainPID=0\nActiveState=activating\nSubState=auto-restart\n",
        "MainPID=0\nActiveState=activating\nSubState=auto-restart-queued\n",
    ] {
        assert!(state(text).ended().is_some(), "{text}");
    }
    assert_eq!(
        state("ActiveState=activating\nSubState=start\n").ended(),
        None
    );
    // Nothing known is no proof of an end.
    assert_eq!(state("").ended(), None);
}

#[cfg(unix)]
mod programs {
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    use super::super::{Started, UserUnit};

    /// Writes its arguments to `calls`, then acts as systemd-run: the program after `--`.
    const RUNS: &str = "shift_to_program() { while [ \"$1\" != -- ]; do shift; done; shift; \
                        exec \"$@\"; }\nshift_to_program \"$@\"\n";
    /// As one from before systemd 254, which knows no `--expand-environment`.
    const OLD: &str = "case \"$*\" in *--expand-environment*) exit 1;; esac\n";

    struct Fixture {
        root: tempfile::TempDir,
        unit: UserUnit,
    }

    impl Fixture {
        fn new(systemd_run: &str, systemctl: &str) -> Self {
            let root = tempfile::tempdir().expect("temporary directory");
            for (name, body) in [("systemd-run", systemd_run), ("systemctl", systemctl)] {
                program(
                    root.path(),
                    name,
                    &format!("echo \"{name} $*\" >> \"${{0%/*}}/calls\"\n{body}"),
                );
            }
            // What stands for the updater: it says how it was started.
            program(
                root.path(),
                "up dater",
                "printf '%s|' \"$RDOWNLOADER_USER_UNIT\" \"$PWD\" \"$@\"\n",
            );
            let unit = UserUnit::with_programs("rdownloader.service", root.path()).expect("a unit");
            Self { root, unit }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.root.path().join(name)
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.path("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// Starts the updater, waits for its end, and returns what it wrote to its log.
        fn launch(&self) -> anyhow::Result<String> {
            let log = self.path("updater.log");
            let mut child = self.unit.launch_beside(
                &self.path("up dater"),
                &[OsStr::new("--journal"), OsStr::new("/a b/$HOME 100%")],
                Path::new("/"),
                &log,
            )?;
            assert!(child.wait().expect("the updater").success());
            Ok(std::fs::read_to_string(log).expect("the updater's log"))
        }
    }

    fn program(folder: &Path, name: &str, body: &str) {
        let path = folder.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write a stand-in");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("make it a program");
    }

    const SAID: &str = "rdownloader.service|/|--journal|/a b/$HOME 100%|";

    #[test]
    fn the_updater_gets_a_scope_of_its_own() {
        let fixture = Fixture::new(RUNS, "exit 1\n");
        assert_eq!(fixture.launch().expect("started"), SAID);
        let options = "systemd-run --user --scope --quiet --collect --expand-environment=no --";
        assert_eq!(
            fixture.calls(),
            [
                format!("{options} true"),
                format!(
                    "{options} {} --journal /a b/$HOME 100%",
                    fixture.path("up dater").display()
                ),
            ]
        );
    }

    #[test]
    fn an_older_systemd_is_asked_without_the_option_it_does_not_know() {
        let fixture = Fixture::new(&format!("{OLD}{RUNS}"), "exit 1\n");
        assert_eq!(fixture.launch().expect("started"), SAID);
        let calls = fixture.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[2].starts_with("systemd-run --user --scope --quiet --collect -- "));
    }

    /// Without a scope the unit decides: it leaves the updater alone, or no updater starts.
    #[test]
    fn without_a_scope_the_units_kill_mode_decides() {
        let alone = Fixture::new("exit 1\n", "echo KillMode=process\n");
        assert_eq!(alone.launch().expect("started"), SAID);
        for answer in [
            "echo KillMode=control-group\n",
            "echo KillMode=mixed\n",
            "exit 1\n",
        ] {
            let fixture = Fixture::new("exit 1\n", answer);
            let error = fixture
                .launch()
                .expect_err("the unit would end the updater");
            assert!(error.to_string().contains("rdownloader.service"), "{error}");
            assert!(!fixture.path("updater.log").exists(), "{answer}");
        }
    }

    #[test]
    fn the_service_is_started_watched_and_ended_through_its_unit() {
        let fixture = Fixture::new(
            "exit 1\n",
            "[ \"$2\" = show ] && printf 'MainPID=42\\nActiveState=active\\nSubState=running\\n'\nexit 0\n",
        );
        fixture.unit.start().expect("started");
        let mut started = Started::Unit(fixture.unit.clone());
        assert_eq!(started.ended(), None);
        assert!(started.is(42));
        assert!(!started.is(43));
        started.end();
        let calls = fixture.calls();
        assert_eq!(
            calls.first().map(String::as_str),
            Some("systemctl --user start rdownloader.service")
        );
        assert_eq!(
            calls.last().map(String::as_str),
            Some("systemctl --user stop rdownloader.service")
        );
    }

    #[test]
    fn a_unit_systemd_does_not_start_is_an_error_with_its_words() {
        let fixture = Fixture::new("exit 1\n", "echo 'Unit not found.' >&2\nexit 5\n");
        let error = fixture.unit.start().expect_err("no such unit");
        assert!(error.to_string().contains("Unit not found."), "{error}");
    }
}
