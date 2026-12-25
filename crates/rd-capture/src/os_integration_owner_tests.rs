//! Whose an integration's entries are (RD-1680-02), on a registry and folders of the tests' own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{
    Kind, RegistryEntry, RemovalStep, desktop_program, desktop_quote, windows_entries,
    windows_removal,
};

const OWN: &str = r"C:\Programs\rDownloader\rdownloader-capture.exe";
const PORTABLE: &str = r"D:\Portable\rdownloader-capture.exe";
const EXTENSION: &str = r"HKCU\Software\Classes\.nzb";

/// Key and value name (`""` for the default value) to value.
type Registry = BTreeMap<(String, String), String>;

fn write(registry: &mut Registry, entries: &[RegistryEntry]) {
    for entry in entries {
        registry.insert(
            (entry.key.clone(), entry.name.unwrap_or("").to_owned()),
            entry.value.clone(),
        );
    }
}

fn set(registry: &mut Registry, key: &str, name: &str, value: &str) {
    registry.insert((key.to_owned(), name.to_owned()), value.to_owned());
}

/// Removes `kind` for the copy at `own` from `registry` as the Windows half does; returns the
/// program whose entries stayed.
fn remove(registry: &mut Registry, kind: Kind, own: &str) -> Option<PathBuf> {
    let read = |key: &str, name: Option<&str>| {
        registry
            .get(&(key.to_owned(), name.unwrap_or("").to_owned()))
            .cloned()
    };
    let (steps, kept) = windows_removal(&windows_entries(kind, own), Path::new(own), read);
    for step in steps {
        match step {
            RemovalStep::Key(removed) => registry.retain(|(key, _), _| {
                key.strip_prefix(&removed)
                    .is_none_or(|rest| !rest.is_empty() && !rest.starts_with('\\'))
            }),
            RemovalStep::Value(key, name) => {
                registry.remove(&(key, name.unwrap_or("").to_owned()));
            }
            // A key without values is not in the map at all.
            RemovalStep::KeyIfEmpty(_) => {}
        }
    }
    kept
}

fn installed(kind: Kind, executable: &str) -> Registry {
    let mut registry = Registry::new();
    write(&mut registry, &windows_entries(kind, executable));
    registry
}

#[test]
fn removing_ones_own_leaves_nothing() {
    for kind in [Kind::Association, Kind::Scheme] {
        let mut registry = installed(kind, OWN);
        assert_eq!(remove(&mut registry, kind, OWN), None);
        assert!(registry.is_empty(), "{registry:?}");
        // Twice is as good as once.
        assert_eq!(remove(&mut registry, kind, OWN), None);
    }
}

#[test]
fn another_copys_entries_stay() {
    for kind in [Kind::Association, Kind::Scheme] {
        let before = installed(kind, PORTABLE);
        let mut registry = before.clone();
        assert_eq!(
            remove(&mut registry, kind, OWN),
            Some(PathBuf::from(PORTABLE))
        );
        assert_eq!(registry, before);
    }
}

/// Another program became the default for `.nzb` after the agent: its default and its values stay,
/// also the type both would write alike, while the agent's own keys go.
#[test]
fn a_file_type_another_program_took_over_stays_its_own() {
    let mut registry = installed(Kind::Association, OWN);
    set(&mut registry, EXTENSION, "", "SABnzbd.nzb");
    remove(&mut registry, Kind::Association, OWN);
    let left: Vec<_> = registry.into_iter().collect();
    assert_eq!(
        left,
        [
            (
                (EXTENSION.to_owned(), String::new()),
                "SABnzbd.nzb".to_owned()
            ),
            (
                (EXTENSION.to_owned(), "Content Type".to_owned()),
                "application/x-nzb".to_owned()
            ),
        ]
    );
}

/// While the agent is the default, only its own values leave the shared key, which goes only when
/// it is empty.
#[test]
fn what_others_keep_under_the_file_type_stays() {
    let mut registry = installed(Kind::Association, OWN);
    let others = format!(r"{EXTENSION}\OpenWithProgids");
    set(&mut registry, &others, "SABnzbd.nzb", "");
    remove(&mut registry, Kind::Association, OWN);
    assert_eq!(
        registry.keys().collect::<Vec<_>>(),
        [&(others, "SABnzbd.nzb".to_owned())]
    );
    let entries = windows_entries(Kind::Association, OWN);
    let registry = installed(Kind::Association, OWN);
    let (steps, _) = windows_removal(&entries, Path::new(OWN), |key, name| {
        registry
            .get(&(key.to_owned(), name.unwrap_or("").to_owned()))
            .cloned()
    });
    assert!(!steps.contains(&RemovalStep::Key(EXTENSION.to_owned())));
    let last = |wanted: &RemovalStep| steps.iter().rposition(|step| step == wanted);
    assert!(
        last(&RemovalStep::KeyIfEmpty(EXTENSION.to_owned()))
            > last(&RemovalStep::Value(
                EXTENSION.to_owned(),
                Some("Content Type")
            )),
        "{steps:?}"
    );
}

/// Every entry names the command that says whose it is, and that command is one that is written.
#[test]
fn every_entry_belongs_to_a_command() {
    for kind in [Kind::Association, Kind::Scheme] {
        let entries = windows_entries(kind, OWN);
        for entry in &entries {
            assert!(
                entries.iter().any(|command| command.key == entry.command
                    && command.name.is_none()
                    && command.value.starts_with(&format!("\"{OWN}\" "))),
                "{} belongs to {}",
                entry.key,
                entry.command
            );
        }
    }
}

/// A path is read out of a desktop entry as it was written into it, and out of one that was
/// written before the second layer of escapes.
#[test]
fn a_desktop_entry_names_its_program() {
    for path in [
        "/opt/rd/capture",
        "/tmp/Portable 100%/$Tools/\"capture\"",
        r"/opt/a\b/`x`/c~d",
        "/home/O'Reilly/capture",
    ] {
        let quoted = desktop_quote(Path::new(path)).expect("a path");
        let entry = format!("[Desktop Entry]\nType=Application\nExec={quoted} handle -- %u\n");
        assert_eq!(
            desktop_program(&entry),
            Some(PathBuf::from(path)),
            "{entry}"
        );
    }
    assert_eq!(
        desktop_program(r#"Exec="/tmp/\$Tools/\"capture\"" open %F"#),
        Some(PathBuf::from("/tmp/$Tools/\"capture\""))
    );
    assert_eq!(
        desktop_program("Exec=nzbget-open --add %f"),
        Some(PathBuf::from("nzbget-open"))
    );
    assert_eq!(desktop_program("[Desktop Entry]\nType=Application\n"), None);
}

/// The files below a data folder of the test's own: this copy's go, with the MIME packages of the
/// association, and another copy's stay with theirs.
#[cfg(target_os = "linux")]
#[test]
fn the_linux_files_go_with_the_copy_that_wrote_them() {
    let data = std::env::temp_dir().join(format!("rd-desktop-entry-{}", std::process::id()));
    let own = Path::new("/opt/one/rdownloader-capture");
    let other = Path::new("/opt/two/rdownloader-capture");
    let association = data.join("applications/rdownloader-capture.desktop");
    let scheme = data.join("applications/rdownloader-scheme.desktop");
    let mime = data.join("mime/packages/rdownloader-nzb.xml");
    for file in [&association, &mime] {
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
    }
    let rendered = super::render_linux_desktop(other).expect("render");
    std::fs::write(&association, rendered).expect("write");
    let rendered = super::render_linux_scheme_desktop(own).expect("render");
    std::fs::write(&scheme, rendered).expect("write");
    std::fs::write(&mime, "").expect("write");

    let kept = super::remove_linux_files(&data, Kind::Association, own).expect("kept");
    assert_eq!(kept.as_deref(), Some(other));
    assert!(association.exists() && mime.exists());
    let kept = super::remove_linux_files(&data, Kind::Scheme, own).expect("removed");
    assert_eq!(kept, None);
    assert!(!scheme.exists() && association.exists() && mime.exists());
    for _ in 0..2 {
        let kept = super::remove_linux_files(&data, Kind::Association, other).expect("removed");
        assert_eq!(kept, None);
        assert!(!association.exists() && !mime.exists());
    }
    std::fs::remove_dir_all(&data).expect("clean up");
}
