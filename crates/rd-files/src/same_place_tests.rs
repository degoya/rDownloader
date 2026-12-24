//! Two ways to one place, and places that only look alike (RD-1640-10).

use std::io::{Error, ErrorKind};

use super::{Shared, differ_by_case_at_most, folders_overlap, judge, leads_to, same_folder};

fn refused() -> std::io::Result<bool> {
    Err(Error::from(ErrorKind::PermissionDenied))
}

#[tokio::test]
async fn two_folders_are_two_and_no_probe_stays_in_them() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (one, other) = (directory.path().join("one"), directory.path().join("other"));
    std::fs::create_dir(&one).expect("folder");
    assert!(!same_folder(&one, &other).await.expect("one is missing"));
    std::fs::create_dir(&other).expect("folder");
    assert!(!same_folder(&one, &other).await.expect("two folders"));
    assert!(same_folder(&one, &one).await.expect("itself"));
    let around = one.join("..").join("one");
    assert!(same_folder(&one, &around).await.expect("a way around"));
    for folder in [&one, &other] {
        assert_eq!(std::fs::read_dir(folder).expect("list").count(), 0);
    }
}

/// RD-1650-05: what is deleted in one of the two can be missing in the other.
#[tokio::test]
async fn folders_overlap_when_they_are_one_or_one_is_inside_the_other() {
    let directory = tempfile::tempdir().expect("tempdir");
    let folder = |name: &str| directory.path().join(name);
    std::fs::create_dir_all(folder("Release/Extras/Deep")).expect("folders");
    std::fs::create_dir_all(folder("Release 2")).expect("folder");
    std::fs::create_dir_all(folder("Other/Release")).expect("folder");
    let release = folder("Release");
    for (other, expected) in [
        ("Release", true),
        ("Release 2/../Release", true),
        ("Release/Extras/Deep", true),
        (".", true),
        // The beginning of a name is not a folder around it, and one name can be there twice.
        ("Release 2", false),
        ("Other/Release", false),
        ("Missing", false),
        ("Release/Missing", false),
    ] {
        let other = folder(other);
        for (one, other) in [(&release, &other), (&other, &release)] {
            assert_eq!(
                folders_overlap(one, other).await.expect("an answer"),
                expected,
                "{} and {}",
                one.display(),
                other.display()
            );
        }
    }
    for name in ["Release 2", "Other/Release"] {
        let left = std::fs::read_dir(folder(name)).expect("list").count();
        assert_eq!(left, 0, "a probe stayed in {name}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_folder_or_into_it_overlaps() {
    let directory = tempfile::tempdir().expect("tempdir");
    let release = directory.path().join("Release");
    std::fs::create_dir_all(release.join("Extras")).expect("folders");
    for (name, target) in [("way", release.clone()), ("inside", release.join("Extras"))] {
        let link = directory.path().join(name);
        std::os::unix::fs::symlink(target, &link).expect("link");
        assert!(
            folders_overlap(&release, &link).await.expect("asked"),
            "{name}"
        );
        assert!(
            folders_overlap(&link, &release).await.expect("asked"),
            "{name}"
        );
    }
}

/// A path below a file is a folder that is not there, not an error.
#[tokio::test]
async fn a_folder_below_a_file_is_missing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let file = directory.path().join("file");
    std::fs::write(&file, b"").expect("write");
    let below = file.join("folder");
    assert!(!same_folder(directory.path(), &below).await.expect("none"));
}

#[test]
fn the_probes_decide_together() {
    let said = |there, back| judge(there, back).expect("an answer");
    assert_eq!(said(Ok(true), Ok(true)), Shared::All);
    assert_eq!(said(Ok(true), Ok(false)), Shared::Part);
    assert_eq!(said(Ok(false), Ok(false)), Shared::Nothing);
    // One of them cannot be written to.
    assert_eq!(said(refused(), Ok(true)), Shared::All);
    assert_eq!(said(Ok(false), refused()), Shared::Nothing);
    assert!(
        judge(refused(), refused()).is_err(),
        "nobody can tell, so nothing may be removed"
    );
}

#[tokio::test]
async fn equal_names_in_two_folders_are_two_files() {
    let directory = tempfile::tempdir().expect("tempdir");
    let file = directory.path().join("a.bin");
    std::fs::write(&file, b"payload").expect("write");
    let folder = directory.path().join("folder");
    std::fs::create_dir(&folder).expect("folder");
    let linked = folder.join("a.bin");
    std::fs::hard_link(&file, &linked).expect("hard link");
    assert!(!leads_to(&linked, &file).await.expect("two names"));
    let beside = directory.path().join("b.bin");
    std::fs::hard_link(&file, &beside).expect("hard link");
    // macOS may answer with either name for both; the original then stays.
    if !cfg!(target_os = "macos") {
        assert!(!leads_to(&beside, &file).await.expect("two names"));
    }
    assert!(leads_to(&file, &file).await.expect("itself"));
}

#[cfg(unix)]
#[tokio::test]
async fn links_are_followed_to_the_file_and_not_from_it() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("tempdir");
    let (real, way) = (directory.path().join("real"), directory.path().join("way"));
    std::fs::create_dir(&real).expect("folder");
    symlink(&real, &way).expect("link to the folder");
    assert!(same_folder(&real, &way).await.expect("one folder"));
    let file = real.join("a.bin");
    std::fs::write(&file, b"payload").expect("write");
    assert!(leads_to(&way.join("a.bin"), &file).await.expect("itself"));

    let (near, far) = (directory.path().join("near"), directory.path().join("far"));
    symlink("way/a.bin", &near).expect("a relative link");
    symlink(&near, &far).expect("a link to the link");
    for link in [&near, &far] {
        assert!(leads_to(link, &file).await.expect("followed"));
        // Without the link the file is still there.
        assert!(!leads_to(&file, link).await.expect("the other way"));
    }
    assert!(leads_to(&far, &near).await.expect("it is on the way"));

    let circle = directory.path().join("circle");
    symlink(&circle, &circle).expect("a circle");
    assert!(leads_to(&circle, &file).await.is_err());
}

#[test]
fn names_are_compared_without_regard_to_case_and_nothing_else() {
    let alike = |one: &str, other: &str| differ_by_case_at_most(one.as_ref(), other.as_ref());
    assert!(alike("Release.BIN", "release.bin"));
    assert!(alike("\u{dc}ber.mkv", "\u{fc}ber.mkv"));
    assert!(!alike("release.bin", "release (1).bin"));
    assert!(!alike("release.bin", "release_bin"));
}

/// Where the case counts, two spellings are two places, with a file of its own in each. Hard
/// links of such names pass for one file: the original stays, which loses nothing.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn other_case_is_another_place_where_the_case_counts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (upper, lower) = (
        directory.path().join("Release"),
        directory.path().join("release"),
    );
    for folder in [&upper, &lower] {
        std::fs::create_dir(folder).expect("folder");
    }
    assert!(!same_folder(&upper, &lower).await.expect("two folders"));
    let (file, other) = (upper.join("A.bin"), upper.join("a.bin"));
    std::fs::write(&file, b"payload").expect("write");
    std::fs::write(&other, b"payload").expect("write");
    assert!(!leads_to(&other, &file).await.expect("two files"));
    std::fs::remove_file(&other).expect("remove");
    std::fs::hard_link(&file, &other).expect("hard link");
    assert!(leads_to(&other, &file).await.expect("told apart by nobody"));
}

/// Windows and most macOS drives find a name in whatever case it is asked for.
#[cfg(windows)]
#[tokio::test]
async fn other_case_is_the_same_place() {
    let directory = tempfile::tempdir().expect("tempdir");
    let file = directory.path().join("Release.bin");
    std::fs::write(&file, b"payload").expect("write");
    let lower = directory.path().join("release.bin");
    assert!(leads_to(&lower, &file).await.expect("one file"));
    let upper = directory.path().to_string_lossy().to_uppercase();
    let upper = std::path::Path::new(&upper);
    assert!(
        same_folder(directory.path(), upper)
            .await
            .expect("one folder")
    );
}
