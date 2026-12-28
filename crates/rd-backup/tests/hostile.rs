//! Archives built by hand to break the reader (RD-1190-22): a link member, a member twice, a
//! member longer than its manifest entry, and since RD-1620-19 a manifest that itself names a path
//! outside the folder or a member that is not there -- through the unpack and the preview alike. The archive is written only by `write_archive`, so each
//! forged one is built here from the same pieces, sealed with the right key -- what an attacker
//! who knows the passphrase could hand over.

use std::io::Write as _;

use rd_backup::{BackupKey, ManifestPart, PartKind, archive::extract_archive};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

/// What follows the tar stream's end mark in every forged archive: several sealed chunks.
const TAIL: usize = 4 << 20;

/// One member of a forged archive: its name, its tar type and its bytes.
struct Member<'a> {
    name: &'a str,
    kind: tar::EntryType,
    content: &'a [u8],
}

fn plain<'a>(name: &'a str, content: &'a [u8]) -> Member<'a> {
    Member {
        name,
        kind: tar::EntryType::Regular,
        content,
    }
}

/// Seals a manifest naming `settings.json` with `stated` as its content, followed by `members`.
async fn forged(
    directory: &TempDir,
    stated: &[u8],
    members: &[Member<'_>],
) -> (std::path::PathBuf, BackupKey) {
    forged_naming(directory, "settings.json", stated, members).await
}

/// The same with the manifest's one part called `part`: a torrent file unless it is the settings,
/// whose name is fixed.
async fn forged_naming(
    directory: &TempDir,
    part: &str,
    stated: &[u8],
    members: &[Member<'_>],
) -> (std::path::PathBuf, BackupKey) {
    let part = ManifestPart {
        name: part.to_owned(),
        kind: if part == "settings.json" {
            PartKind::Settings
        } else {
            PartKind::TorrentFile
        },
        size: stated.len() as u64,
        sha256: hex::encode(Sha256::digest(stated)),
    };
    forged_with(directory, vec![part], members).await
}

async fn forged_with(
    directory: &TempDir,
    parts: Vec<ManifestPart>,
    members: &[Member<'_>],
) -> (std::path::PathBuf, BackupKey) {
    let key = BackupKey::derive_new("correct horse battery")
        .await
        .expect("key");
    let manifest = rd_backup::Manifest::new(rd_core::Timestamp::now(), "test".to_owned(), parts);
    let archive = directory.path().join("forged.rdbackup");
    let file = std::fs::File::create(&archive).expect("create");
    let sealing = rd_backup::stream::SealingWriter::new(file, &key).expect("seal");
    let mut builder = tar::Builder::new(sealing);
    let manifest_bytes = serde_json::to_vec(&manifest).expect("manifest");
    append(&mut builder, &plain("manifest.json", &manifest_bytes));
    for member in members {
        append(&mut builder, member);
    }
    let mut sealing = builder.into_inner().expect("tar");
    sealing.write_all(&vec![0; TAIL]).expect("tail");
    sealing.finish().expect("finish");
    (archive, key)
}

fn append(builder: &mut tar::Builder<impl std::io::Write>, member: &Member<'_>) {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(member.kind);
    header.set_size(member.content.len() as u64);
    header.set_mode(0o600);
    if member.kind == tar::EntryType::Symlink {
        header.set_link_name("/etc/passwd").expect("link name");
    }
    // The name goes into the header's field as it is: `append_data` refuses a path with `..`.
    let field = &mut header.as_old_mut().name;
    field[..member.name.len()].copy_from_slice(member.name.as_bytes());
    header.set_cksum();
    builder.append(&header, member.content).expect("member");
}

/// Both readers of an archive on `archive`: why the unpack a restore starts from refused it, and
/// why the read-only pass a preview makes did. The unpack writes into `<directory>/opened`.
async fn both_refuse(
    directory: &TempDir,
    archive: &std::path::Path,
    key: BackupKey,
) -> [String; 2] {
    let opened = directory.path().join("opened");
    std::fs::create_dir(&opened).expect("the folder a restore makes");
    let unpacked = extract_archive(archive, &key, &opened).expect_err("the unpack");
    let read = rd_backup::restore::inspect::read_archive(archive, key, |_| true)
        .await
        .expect_err("the preview");
    assert_eq!(read.code, "backup.restore_damaged");
    [format!("{unpacked:#}"), read.detail]
}

async fn refused(stated: &[u8], members: &[Member<'_>]) -> (String, TempDir) {
    let directory = TempDir::new().expect("temp");
    let (archive, key) = forged(&directory, stated, members).await;
    let opened = directory.path().join("opened");
    let error = extract_archive(&archive, &key, &opened).expect_err("a forged archive");
    (format!("{error:#}"), directory)
}

#[tokio::test]
async fn a_link_member_is_refused_and_never_created() {
    let link = Member {
        name: "settings.json",
        kind: tar::EntryType::Symlink,
        content: b"",
    };
    let (error, directory) = refused(b"{}", &[link]).await;
    assert!(error.contains("not a plain file"), "{error}");
    assert!(
        std::fs::symlink_metadata(directory.path().join("opened/settings.json")).is_err(),
        "the link was created"
    );
}

#[tokio::test]
async fn a_member_twice_is_refused() {
    let (error, _directory) = refused(
        b"{}",
        &[plain("settings.json", b"{}"), plain("settings.json", b"{}")],
    )
    .await;
    assert!(error.contains("there twice"), "{error}");
}

#[tokio::test]
async fn a_member_longer_than_its_manifest_entry_is_refused() {
    let (error, _directory) = refused(b"{}", &[plain("settings.json", b"{\"forged\":true}")]).await;
    assert!(
        error.contains("does not match its manifest entry"),
        "{error}"
    );
}

/// A member and its manifest entry agree on a name outside the folder. The manifest vouches for
/// the member, so the check of the name is all that decides (RD-1620-19).
#[tokio::test]
async fn a_name_outside_the_folder_is_refused_even_when_the_manifest_carries_it() {
    let directory = TempDir::new().expect("temp");
    let outside = directory.path().join("outside.json");
    let absolute = outside.to_str().expect("a UTF-8 path");
    for name in ["../outside.json", "parts/../../outside.json", absolute] {
        let folder = TempDir::new_in(directory.path()).expect("temp");
        let (archive, key) = forged_naming(&folder, name, b"{}", &[plain(name, b"{}")]).await;
        for error in both_refuse(&folder, &archive, key).await {
            assert!(error.contains("is not in the manifest"), "{name}: {error}");
        }
        assert!(!folder.path().join("outside.json").exists(), "{name}");
        assert!(!outside.exists(), "{name}");
    }
}

/// A part the manifest names and the archive does not hold: a restore would go on without it.
#[tokio::test]
async fn a_member_the_manifest_names_and_the_archive_lacks_is_refused() {
    let directory = TempDir::new().expect("temp");
    let (archive, key) = forged(&directory, b"{}", &[]).await;
    for error in both_refuse(&directory, &archive, key).await {
        assert!(
            error.contains("archive member settings.json is missing"),
            "{error}"
        );
    }
}

/// The preview holds the lists in memory: they have one name each, so a manifest cannot bring two.
#[tokio::test]
async fn a_list_under_another_name_is_refused() {
    let directory = TempDir::new().expect("temp");
    let part = ManifestPart {
        name: "more-settings.json".to_owned(),
        kind: PartKind::Settings,
        size: 2,
        sha256: hex::encode(Sha256::digest(b"{}")),
    };
    let (archive, key) = forged_with(
        &directory,
        vec![part],
        &[plain("more-settings.json", b"{}")],
    )
    .await;
    for error in both_refuse(&directory, &archive, key).await {
        assert!(error.contains("not what the manifest says"), "{error}");
    }
}

/// The stream is damaged behind the last member: whoever stops at the tar's end mark misses it.
#[tokio::test]
async fn a_damaged_tail_is_refused_by_the_preview_too() {
    let directory = TempDir::new().expect("temp");
    let members = [plain("settings.json", b"{}")];
    let (archive, key) = forged(&directory, b"{}", &members).await;
    let mut bytes = std::fs::read(&archive).expect("read");
    *bytes.last_mut().expect("a byte") ^= 1;
    std::fs::write(&archive, bytes).expect("write");
    for error in both_refuse(&directory, &archive, key).await {
        assert!(error.contains("to its end"), "{error}");
    }
}

#[tokio::test]
async fn an_unpacking_past_its_limit_leaves_no_folder() {
    let directory = TempDir::new().expect("temp");
    let members = [plain("settings.json", b"{}")];
    let (archive, key) = forged(&directory, b"{}", &members).await;
    let into = directory.path().join("work");
    let over = rd_backup::restore::inspect::ReadLimit::until(std::time::Instant::now());
    let error = rd_backup::restore::inspect::unpack(&archive, key, &into, over)
        .await
        .expect_err("too late");
    assert_eq!(error.code, "backup.setup_too_slow");
    assert!(!into.exists());
}
