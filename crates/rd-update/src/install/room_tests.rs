use super::*;

const GIB: u64 = 1 << 30;

fn need(folder: &str, bytes: u64) -> Need {
    Need {
        folder: PathBuf::from(folder),
        bytes,
    }
}

/// The first component of a relative path stands in for the file system.
fn first(folder: &Path) -> Option<PathBuf> {
    folder.iter().next().map(PathBuf::from)
}

#[test]
fn folders_on_one_file_system_share_its_free_space() {
    let needs = [need("a/program", 10 * GIB), need("a/data", 20 * GIB)];
    let free = |bytes: u64| shortage(&needs, first, move |_| Ok(bytes));
    assert_eq!(free(33 * GIB), None);
    assert_eq!(
        free(33 * GIB - 1),
        Some(Shortage {
            folder: PathBuf::from("a/data"),
            needed: 33 * GIB,
            available: 33 * GIB - 1,
        })
    );
}

#[test]
fn folders_on_two_file_systems_are_counted_apart() {
    let needs = [need("a/program", 10 * GIB), need("b/data", 20 * GIB)];
    let available = |a: u64, b: u64| {
        shortage(&needs, first, move |folder| {
            Ok(if folder.starts_with("a") { a } else { b })
        })
    };
    assert_eq!(available(11 * GIB, 22 * GIB), None);
    let short = available(100 * GIB, 21 * GIB).expect("the data folder is short");
    assert_eq!(short.folder, PathBuf::from("b/data"));
    assert_eq!((short.needed, short.available), (22 * GIB, 21 * GIB));
    let short = available(10 * GIB, 100 * GIB).expect("the program folder is short");
    assert_eq!(short.folder, PathBuf::from("a/program"));
}

#[test]
fn a_small_update_leaves_the_least_margin() {
    let needs = [need("a/data", 1024)];
    assert_eq!(shortage(&needs, first, |_| Ok(LEAST_MARGIN + 1024)), None);
    assert!(shortage(&needs, first, |_| Ok(LEAST_MARGIN + 1023)).is_some());
}

#[test]
fn free_space_that_cannot_be_read_refuses_nothing() {
    let needs = [need("a/program", 10 * GIB), need("b/data", 20 * GIB)];
    let unknown = |_: &Path| Err(io::Error::other("not told"));
    assert_eq!(shortage(&needs, first, unknown), None);
    // The other file system is still held to its own.
    let half = shortage(&needs, first, |folder| {
        if folder.starts_with("a") {
            Err(io::Error::other("not told"))
        } else {
            Ok(0)
        }
    });
    assert_eq!(half.expect("short").folder, PathBuf::from("b/data"));
}

#[test]
fn the_database_counts_with_its_journal_once_per_copy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let data = directory.path();
    let database = data.join("rdownloader.sqlite3");
    fs::write(&database, vec![0; 1000]).expect("database");
    fs::write(data.join("rdownloader.sqlite3-wal"), vec![0; 500]).expect("journal file");
    let mut update = Update {
        install_dir: data,
        data_dir: data,
        database: &database,
        artifact_size: 70,
        schema_change: false,
    };
    let bytes = |update: &Update<'_>| needs(update).map(|need| need.bytes);
    // The copy before the update and the way back, and the download.
    assert_eq!(bytes(&update), [140, 2 * 1500 + 70]);
    update.schema_change = true;
    assert_eq!(bytes(&update), [140, 3 * 1500 + 70]);

    let download = update_dir(data).join(DOWNLOAD_DIR);
    fs::create_dir_all(&download).expect("folder");
    fs::write(download.join("rdownloader.tar.gz"), vec![0; 70]).expect("download");
    assert_eq!(bytes(&update), [140, 3 * 1500]);
}

#[test]
fn a_refusal_names_the_folder_and_the_bytes() {
    let directory = tempfile::tempdir().expect("tempdir");
    let refused = before_update(&Update {
        install_dir: directory.path(),
        data_dir: directory.path(),
        database: &directory.path().join("rdownloader.sqlite3"),
        artifact_size: u64::MAX / 4,
        schema_change: true,
    })
    .expect_err("too large");
    assert_eq!(refused.code, NOT_ENOUGH_SPACE);
    let shortage = refused.shortage.expect("numbers");
    assert_eq!(shortage.folder, directory.path());
    assert!(shortage.needed > shortage.available);
    assert!(!directory.path().join(".update-probe").exists());
}

#[cfg(unix)]
#[test]
fn two_folders_of_one_disk_are_one_file_system() {
    let directory = tempfile::tempdir().expect("tempdir");
    let inner = directory.path().join("inner");
    fs::create_dir(&inner).expect("folder");
    assert!(file_system(&inner).is_some());
    assert_eq!(file_system(&inner), file_system(directory.path()));
}
