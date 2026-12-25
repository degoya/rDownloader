//! Whose a login entry is, on texts and folders of the tests' own.

use std::path::{Path, PathBuf};

use super::{
    AutostartState, Entry, Removal, Switch, command_line_program, plist_program, removal,
    same_text, state, switched_off_in_windows, unit_program,
};

fn entry(program: &str, switch: Switch) -> Option<Entry> {
    Some(Entry {
        program: Some(PathBuf::from(program)),
        switch,
    })
}

const OWN: &str = "/portable/one/rdownloader-capture";
const OTHER: &str = "/portable/two/rdownloader-capture";

#[test]
fn an_entry_is_on_only_for_the_copy_it_starts() {
    let own = Path::new(OWN);
    assert_eq!(state(None, own), AutostartState::Off);
    assert_eq!(state(entry(OWN, Switch::On), own), AutostartState::On);
    assert_eq!(state(entry(OWN, Switch::Off), own), AutostartState::Off);
    assert_eq!(
        state(entry(OWN, Switch::OffInSystem), own),
        AutostartState::SwitchedOff
    );
    for switch in [Switch::On, Switch::OffInSystem] {
        assert_eq!(
            state(entry(OTHER, switch), own),
            AutostartState::Elsewhere(Some(PathBuf::from(OTHER)))
        );
    }
    let unreadable = Entry {
        program: None,
        switch: Switch::On,
    };
    assert_eq!(
        state(Some(unreadable), own),
        AutostartState::Elsewhere(None)
    );
}

#[test]
fn only_the_copy_an_entry_starts_removes_it() {
    let own = Path::new(OWN);
    assert_eq!(removal(None, own), Removal::Removed);
    for switch in [Switch::On, Switch::Off, Switch::OffInSystem] {
        assert_eq!(removal(entry(OWN, switch), own), Removal::Removed);
        assert_eq!(
            removal(entry(OTHER, switch), own),
            Removal::Kept(Some(PathBuf::from(OTHER)))
        );
    }
}

/// The state's words tell a copy that is there from a folder that moved away.
#[test]
fn the_state_names_the_program_and_whether_it_is_there() {
    let root = tempfile::tempdir().expect("temporary directory");
    let there = root.path().join("rdownloader");
    std::fs::write(&there, "").expect("write the program");
    let said = |program: &Path| AutostartState::Elsewhere(Some(program.to_owned())).to_string();
    assert!(said(&there).starts_with("set for another copy: "));
    let gone = root.path().join("moved/rdownloader");
    assert!(said(&gone).starts_with("set for a program that is not there: "));
    assert!(said(&gone).contains(gone.to_str().expect("UTF-8")));
}

#[test]
fn windows_paths_are_compared_without_case_and_separator() {
    let left = Path::new(r"C:\Tools\rDownloader\rdownloader-capture.exe");
    let right = Path::new("c:/tools/RDOWNLOADER/rdownloader-capture.EXE");
    assert!(same_text(left, right, true));
    assert!(!same_text(left, right, false));
    assert!(!same_text(
        left,
        Path::new(r"C:\Tools\Two\rdownloader-capture.exe"),
        true
    ));
}

/// A link to the program is the program; two copies of the same bytes are two programs.
#[cfg(unix)]
#[test]
fn a_link_to_the_program_is_the_program() {
    let root = tempfile::tempdir().expect("temporary directory");
    let program = root.path().join("program");
    let copy = root.path().join("copy");
    let link = root.path().join("link");
    std::fs::write(&program, "x").expect("write");
    std::fs::write(&copy, "x").expect("write");
    std::os::unix::fs::symlink(&program, &link).expect("link");
    assert!(super::same_program(&link, &program));
    assert!(!super::same_program(&copy, &program));
    assert!(!super::same_program(&root.path().join("gone"), &program));
}

#[test]
fn the_program_of_a_command_line() {
    for (command, program) in [
        (
            r#""C:\Program Files\rDownloader\rdownloader-capture.exe" run --autostart"#,
            Some(r"C:\Program Files\rDownloader\rdownloader-capture.exe"),
        ),
        (
            r"C:\Program Files\SABnzbd\SABnzbd.EXE -f %1",
            Some(r"C:\Program Files\SABnzbd\SABnzbd.EXE"),
        ),
        (r#"wscript.exe "C:\x\rdownloader.vbs""#, Some("wscript.exe")),
        (r"C:\my.exefiles\x.exe", Some(r"C:\my.exefiles\x.exe")),
        ("notepad %1", Some("notepad")),
        (r#""""#, None),
        ("  ", None),
    ] {
        assert_eq!(
            command_line_program(command),
            program.map(PathBuf::from),
            "{command}"
        );
    }
}

#[test]
fn what_windows_keeps_beside_a_run_value_says_on_or_off() {
    let on: [Option<&[u8]>; 4] = [None, Some(&[]), Some(&[2, 0, 0, 0]), Some(&[6, 0, 0, 0])];
    for approval in on {
        assert!(!switched_off_in_windows(approval), "{approval:?}");
    }
    assert!(switched_off_in_windows(Some(&[
        3, 0, 0, 0, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0xda, 1
    ])));
}

#[test]
fn the_program_of_a_unit() {
    for (command, program) in [
        // The deb and rpm packages' unit.
        (
            "ExecStart=/usr/lib/rdownloader/rdownloader serve",
            Some("/usr/lib/rdownloader/rdownloader"),
        ),
        (
            r#"ExecStart="/home/me/Portable 100%%/rdownloader" serve"#,
            Some("/home/me/Portable 100%/rdownloader"),
        ),
        (
            r#"ExecStart=:/bin/sh -c "exec \"$0\" \"$@\"" "/home/O'Reilly/a\\b\"c $HOME/rdownloader-capture" run"#,
            Some(r#"/home/O'Reilly/a\b"c $HOME/rdownloader-capture"#),
        ),
        ("ExecStart=", None),
        ("Description=no program", None),
    ] {
        let unit = format!("[Unit]\nDescription=x\n\n[Service]\n{command}\nRestart=no\n");
        assert_eq!(unit_program(&unit), program.map(PathBuf::from), "{command}");
    }
}

#[test]
fn the_program_of_a_launch_agent() {
    let plist = "<dict>\n  <key>Label</key>\n  <string>org.rdownloader.service</string>\n  \
         <key>ProgramArguments</key>\n  <array>\n    \
         <string>/Users/me/Portable 100% &amp; O&apos;Reilly/rdownloader</string>\n    \
         <string>serve</string>\n  </array>\n</dict>";
    assert_eq!(
        plist_program(plist),
        Some(PathBuf::from(
            "/Users/me/Portable 100% & O'Reilly/rdownloader"
        ))
    );
    assert_eq!(plist_program("<dict></dict>"), None);
}
