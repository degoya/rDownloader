//! The user's own scripts and the archive password list in a full backup (RD-1650-19): they travel
//! sealed, come back with their executable bit, take the place of what is there without losing it,
//! and leave everything alone when the backup has none.

mod roll_back_state;

use std::fs;
use std::path::{Path, PathBuf};

use rd_backup::archive::{digest_file, extract_archive, write_archive};
use rd_backup::manifest::{
    DATABASE_PART, MAX_SCRIPTS, PASSWORD_LIST_PART, SCRIPTS_FOLDER_LEFT_OUT, SCRIPTS_PREFIX,
};
use rd_backup::restore::cutover::{self, Cutover, Layout, Phase};
use rd_backup::restore::inspect::read_archive;
use rd_backup::{
    BackupKey, BackupSources, FORMAT_VERSION, Manifest, ManifestPart, PartKind, SealedBackup,
    UserFiles, seal_backup, staging_root,
};
use roll_back_state::{DATABASE, ORIGINAL, RESTORED, mark, put, tree, write};
use tempfile::TempDir;

const CANARY: &str = "archive-password-list-canary";
const SCRIPT_CANARY: &str = "script-content-canary";

async fn key() -> BackupKey {
    BackupKey::derive_new("correct horse battery")
        .await
        .expect("key")
}

/// Seals a backup of an empty database in `<directory>/data` with `user_files`.
async fn sealed(directory: &Path, key: &BackupKey, user_files: UserFiles) -> SealedBackup {
    let data = directory.join("data");
    let database = rd_db::Database::open(data.join(DATABASE))
        .await
        .expect("database");
    seal_backup(
        &database,
        BackupSources {
            settings_bundle: b"{}".to_vec(),
            torrent_session: None,
            torrent_files: None,
            user_files,
            plugins: None,
            credentials: None,
            app_version: "1.65.0-test".to_owned(),
            instance_id: "0a1b2c3d".to_owned(),
        },
        key,
        &staging_root(&data),
        "run",
        rd_core::Timestamp::now(),
    )
    .await
    .expect("backup")
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

#[tokio::test]
async fn scripts_and_the_password_list_travel_sealed_and_come_back_as_they_were() {
    let directory = TempDir::new().expect("temp");
    let scripts = directory.path().join("own scripts");
    let list = directory.path().join("lists/words.txt");
    write(&scripts.join("notify.sh"), SCRIPT_CANARY.as_bytes());
    write(&scripts.join("lib/helper.py"), b"print()");
    write(&list, format!("one\n{CANARY}\n").as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(scripts.join("notify.sh"), fs::Permissions::from_mode(0o755))
            .expect("executable");
        std::os::unix::fs::symlink("/etc/passwd", scripts.join("link.sh")).expect("link");
    }
    let key = key().await;
    let sealed = sealed(
        directory.path(),
        &key,
        UserFiles {
            scripts: Some(scripts),
            password_list: Some(list),
        },
    )
    .await;

    let raw = fs::read(&sealed.path).expect("archive");
    for needle in [CANARY, SCRIPT_CANARY] {
        assert!(
            !raw.windows(needle.len())
                .any(|window| window == needle.as_bytes()),
            "{needle} is readable in the archive"
        );
    }
    let manifest = &sealed.manifest;
    assert_eq!(
        manifest.part("scripts/notify.sh").expect("script").kind,
        PartKind::Script
    );
    assert_eq!(
        manifest.part("scripts/lib/helper.py").expect("module").kind,
        PartKind::Script
    );
    assert_eq!(
        manifest.part(PASSWORD_LIST_PART).expect("list").kind,
        PartKind::PasswordList
    );
    assert!(manifest.part("scripts/link.sh").is_none());

    let opened = directory.path().join("opened");
    extract_archive(&sealed.path, &key, &opened).expect("extract");
    assert_eq!(
        fs::read_to_string(opened.join("scripts/notify.sh")).expect("script"),
        SCRIPT_CANARY
    );
    assert_eq!(
        fs::read_to_string(opened.join(PASSWORD_LIST_PART)).expect("list"),
        format!("one\n{CANARY}\n")
    );
    #[cfg(unix)]
    {
        // The link is not followed, and the manifest says that something is missing.
        assert_eq!(manifest.left_out.len(), 1, "{:?}", manifest.left_out);
        assert_eq!(
            manifest.left_out[0].code,
            rd_backup::manifest::SCRIPTS_LEFT_OUT
        );
        assert_eq!(manifest.left_out[0].count, 1);
        assert!(!opened.join("scripts/link.sh").exists());
        assert_ne!(mode(&opened.join("scripts/notify.sh")) & 0o100, 0);
        assert_eq!(mode(&opened.join("scripts/lib/helper.py")) & 0o111, 0);
        assert_eq!(mode(&opened.join(PASSWORD_LIST_PART)), 0o600);
    }
}

/// Too many files, or a folder that holds the data directory itself: the backup is written without
/// the scripts and says so, instead of failing or carrying half of them.
#[tokio::test]
async fn a_scripts_folder_a_backup_cannot_hold_is_left_out_and_named() {
    let directory = TempDir::new().expect("temp");
    let many = directory.path().join("many");
    fs::create_dir_all(&many).expect("folder");
    for index in 0..=MAX_SCRIPTS {
        fs::write(many.join(format!("{index}.sh")), b"x").expect("script");
    }
    let key = key().await;
    for (name, scripts) in [
        ("many", many.clone()),
        ("around the data directory", directory.path().to_path_buf()),
    ] {
        let own = TempDir::new_in(directory.path()).expect("temp");
        let root = if name == "many" {
            own.path()
        } else {
            directory.path()
        };
        let sealed = sealed(
            root,
            &key,
            UserFiles {
                scripts: Some(scripts),
                password_list: None,
            },
        )
        .await;
        assert!(
            sealed
                .manifest
                .parts
                .iter()
                .all(|part| part.kind != PartKind::Script),
            "{name}"
        );
        assert_eq!(sealed.manifest.left_out.len(), 1, "{name}");
        assert_eq!(
            sealed.manifest.left_out[0].code, SCRIPTS_FOLDER_LEFT_OUT,
            "{name}"
        );
    }
}

/// Nothing there is no finding: most installations have neither.
#[tokio::test]
async fn a_missing_scripts_folder_and_list_are_no_part_and_no_note() {
    let directory = TempDir::new().expect("temp");
    let sealed = sealed(
        directory.path(),
        &key().await,
        UserFiles {
            scripts: Some(directory.path().join("no scripts")),
            password_list: Some(directory.path().join("no list.txt")),
        },
    )
    .await;
    assert!(sealed.manifest.left_out.is_empty());
    assert!(
        !sealed
            .manifest
            .parts
            .iter()
            .any(|part| matches!(part.kind, PartKind::Script | PartKind::PasswordList))
    );
}

/// An archive of `parts`, each with the content `x`, at format version `version`.
fn forged(
    directory: &Path,
    key: &BackupKey,
    version: u32,
    parts: &[(String, PartKind)],
) -> PathBuf {
    let staging = directory.join("forged");
    let mut described = Vec::new();
    for (name, kind) in parts {
        let path = staging.join(name);
        write(&path, b"x");
        let (size, sha256) = digest_file(&path).expect("digest");
        described.push(ManifestPart {
            name: name.clone(),
            kind: *kind,
            size,
            sha256,
        });
    }
    let mut manifest = Manifest::new(rd_core::Timestamp::now(), "test".to_owned(), described);
    manifest.format_version = version;
    let archive = directory.join("forged.rdbackup");
    fs::create_dir_all(&staging).expect("staging");
    write_archive(&staging, &manifest, key, &archive).expect("archive");
    archive
}

#[tokio::test]
async fn an_older_format_opens_and_a_newer_one_is_named() {
    let key = key().await;
    for (version, refused) in [
        (1, false),
        (FORMAT_VERSION, false),
        (FORMAT_VERSION + 1, true),
    ] {
        let directory = TempDir::new().expect("temp");
        let archive = forged(
            directory.path(),
            &key,
            version,
            &[("settings.json".to_owned(), PartKind::Settings)],
        );
        let own = BackupKey::from_stored(key.key_bytes(), &key.salt()).expect("key");
        let read = read_archive(&archive, own, |_| false).await;
        match read {
            Ok(_) => assert!(!refused, "format {version} was opened"),
            Err(error) => {
                assert!(refused, "format {version}: {error}");
                assert_eq!(error.code, "backup.restore_format_newer");
            }
        }
    }
}

/// More scripts than a backup ever holds, and a part whose name is not its kind's: neither reader
/// goes on, and nothing is unpacked.
#[tokio::test]
async fn a_forged_archive_cannot_bring_more_or_other_scripts_than_it_says() {
    let key = key().await;
    let many = (0..=MAX_SCRIPTS)
        .map(|index| (format!("{SCRIPTS_PREFIX}/{index}.sh"), PartKind::Script))
        .collect::<Vec<_>>();
    let hidden = vec![("scripts/hidden.sh".to_owned(), PartKind::TorrentFile)];
    let elsewhere = vec![("torrents/run.sh".to_owned(), PartKind::Script)];
    let list = vec![("scripts/passwords.txt".to_owned(), PartKind::PasswordList)];
    for (parts, code) in [
        (many, "backup.restore_scripts_too_large"),
        (hidden, "backup.restore_damaged"),
        (elsewhere, "backup.restore_damaged"),
        (list, "backup.restore_damaged"),
    ] {
        let directory = TempDir::new().expect("temp");
        let archive = forged(directory.path(), &key, FORMAT_VERSION, &parts);
        let opened = directory.path().join("opened");
        assert!(extract_archive(&archive, &key, &opened).is_err(), "{code}");
        assert!(!opened.exists(), "something was unpacked");
        let own = BackupKey::from_stored(key.key_bytes(), &key.salt()).expect("key");
        let error = read_archive(&archive, own, |_| false)
            .await
            .expect_err("a forged archive");
        assert_eq!(error.code, code);
    }
}

/// The live installation of `original` with a restore staged that brings its own scripts and list
/// when `brings` says so.
fn staged(directory: &TempDir, original: bool, brings: bool) -> Layout {
    let data = directory.path().join("live");
    let layout = Layout::new(&data.join(DATABASE));
    put(&data, DATABASE, &[], true, ORIGINAL);
    if original {
        write(&data.join("scripts/mine.sh"), ORIGINAL.as_bytes());
        write(&data.join("passwords.txt"), ORIGINAL.as_bytes());
    }
    let work = directory.path().join("work");
    put(&work, DATABASE_PART, &[], true, RESTORED);
    if brings {
        write(&work.join("scripts/backed up.sh"), RESTORED.as_bytes());
        write(&work.join("passwords.txt"), RESTORED.as_bytes());
    }
    // The marker of `mark` is a file; `stage` wants the value.
    mark(&layout, Phase::Staged);
    let pending = cutover::read_marker(&layout).expect("marker").expect("one");
    fs::remove_file(layout.marker()).expect("marker");
    cutover::stage(&layout, &work, &pending).expect("stage");
    layout
}

fn read(path: PathBuf) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// The entries of the data directory whose name starts with `prefix`.
fn named(layout: &Layout, prefix: &str) -> Vec<PathBuf> {
    fs::read_dir(layout.data())
        .expect("data")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
        })
        .collect()
}

#[test]
fn a_restore_replaces_scripts_and_list_and_keeps_the_earlier_ones_beside_them() {
    let directory = TempDir::new().expect("temp");
    let layout = staged(&directory, true, true);
    // Nothing live changes before the start.
    assert_eq!(
        read(layout.data().join("scripts/mine.sh")).as_deref(),
        Some(ORIGINAL)
    );
    let started = cutover::apply_pending(&layout).expect("start");
    assert!(matches!(started, Cutover::Switched(_)), "{started:?}");
    cutover::finish(&layout).expect("finish");

    let data = layout.data();
    assert_eq!(
        read(data.join("scripts/backed up.sh")).as_deref(),
        Some(RESTORED)
    );
    assert!(!data.join("scripts/mine.sh").exists());
    assert_eq!(read(data.join("passwords.txt")).as_deref(), Some(RESTORED));
    let folders = named(&layout, "scripts-before-restore-");
    assert_eq!(folders.len(), 1, "{folders:?}");
    assert_eq!(read(folders[0].join("mine.sh")).as_deref(), Some(ORIGINAL));
    let lists = named(&layout, "passwords-before-restore-");
    assert_eq!(lists.len(), 1, "{lists:?}");
    assert_eq!(read(lists[0].clone()).as_deref(), Some(ORIGINAL));
    assert!(!layout.previous().exists() && !layout.staged().exists());

    // The next restore, and the starts between them, leave what was kept alone.
    cutover::apply_pending(&layout).expect("start");
    assert_eq!(read(folders[0].join("mine.sh")).as_deref(), Some(ORIGINAL));
}

#[test]
fn a_backup_without_scripts_and_list_leaves_them_as_they_are() {
    let directory = TempDir::new().expect("temp");
    let layout = staged(&directory, true, false);
    cutover::apply_pending(&layout).expect("start");
    cutover::finish(&layout).expect("finish");
    assert_eq!(
        read(layout.data().join("scripts/mine.sh")).as_deref(),
        Some(ORIGINAL)
    );
    assert_eq!(
        read(layout.data().join("passwords.txt")).as_deref(),
        Some(ORIGINAL)
    );
    assert!(named(&layout, "scripts-before-restore-").is_empty());
}

/// Rolled back, with and without scripts on either side: what was there is there again, and what
/// the restore brought is gone from the installation.
#[test]
fn a_roll_back_brings_the_scripts_and_the_list_back() {
    for (original, brings) in [(true, true), (true, false), (false, true), (false, false)] {
        let at = format!("original {original}, brings {brings}");
        let directory = TempDir::new().expect("temp");
        let layout = staged(&directory, original, brings);
        let before = {
            let mut found = tree(layout.data());
            found
                .retain(|(path, _)| !path.starts_with(layout.staged()) && *path != layout.marker());
            found
        };
        cutover::apply_pending(&layout).expect("the start that switches");
        // It never completed.
        let second = cutover::apply_pending(&layout).expect("the next one");
        assert!(matches!(second, Cutover::RolledBack { .. }), "{at}");
        cutover::apply_pending(&layout).expect("one more");
        let mut after = tree(layout.data());
        after.retain(|(path, _)| !path.starts_with(layout.failed()));
        assert_eq!(after, before, "{at}");
    }
}

/// A scripts folder that cannot be moved, as a mounted one: the restore goes on, the folder stays,
/// and the backup's scripts are put beside it.
#[cfg(unix)]
#[test]
fn scripts_that_cannot_make_way_stay_and_the_restored_ones_lie_beside_them() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = TempDir::new().expect("temp");
    let layout = staged(&directory, true, true);
    let scripts = layout.data().join("scripts");
    // A folder that moves to another parent has its `..` rewritten, which takes the right to
    // write into it.
    fs::set_permissions(&scripts, fs::Permissions::from_mode(0o555)).expect("read-only");
    if fs::write(scripts.join("probe"), b"").is_ok() {
        // Root is not held back by a mode.
        return;
    }
    let started = cutover::apply_pending(&layout).expect("start");
    cutover::finish(&layout).expect("finish");
    fs::set_permissions(&scripts, fs::Permissions::from_mode(0o755)).expect("writable");
    assert!(matches!(started, Cutover::Switched(_)), "{started:?}");
    assert_eq!(
        read(layout.data().join(DATABASE)).as_deref(),
        Some(RESTORED)
    );
    assert_eq!(read(scripts.join("mine.sh")).as_deref(), Some(ORIGINAL));
    let beside = named(&layout, "scripts-from-backup-");
    assert_eq!(beside.len(), 1, "{beside:?}");
    assert_eq!(
        read(beside[0].join("backed up.sh")).as_deref(),
        Some(RESTORED)
    );
}

/// What an earlier restore set aside and could not put away is kept before the next one clears it.
#[test]
fn a_folder_left_in_restore_previous_is_kept_before_the_next_restore() {
    let directory = TempDir::new().expect("temp");
    let data = directory.path().join("live");
    let layout = Layout::new(&data.join(DATABASE));
    put(&data, DATABASE, &[], true, ORIGINAL);
    write(
        &layout.previous().join("scripts/earlier.sh"),
        ORIGINAL.as_bytes(),
    );
    cutover::apply_pending(&layout).expect("start");
    assert!(!layout.previous().exists());
    let kept = named(&layout, "scripts-before-restore-");
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(read(kept[0].join("earlier.sh")).as_deref(), Some(ORIGINAL));
}
