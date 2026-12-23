//! The narrow reads at the end of a Usenet file (RD-1630-01): each says what the whole NZB would
//! have said.

use rd_core::{DownloadId, DownloadKind, DownloadState, NzbFileStatus, NzbSegmentState, PackageId};

use super::{dropped_nzb, temp_database};
use crate::{NewDownload, NewNzbFile, NewNzbImport, NewNzbSegment, NewPackage, NzbFileDamage};

/// An import of three files, whose articles weigh 100, 200 and 300 bytes each.
fn release(name: &str, digest: &str) -> NewNzbImport {
    let source = rd_core::IngressSource::Manual;
    NewNzbImport {
        files: (1..=3)
            .map(|file| NewNzbFile {
                subject: format!("{name}.part{file}.rar"),
                poster: "poster".to_owned(),
                groups: vec!["alt.binaries.test".to_owned()],
                segments: (1..=3)
                    .map(|number| NewNzbSegment {
                        number,
                        bytes: u64::from(number) * 100,
                        message_id: format!("{name}-{file}-{number}@example.test"),
                    })
                    .collect(),
            })
            .collect(),
        ..dropped_nzb(name, &digest.repeat(32), None, source, None)
    }
}

/// The refused weight as the whole read has it.
fn refused(file: &NzbFileStatus) -> u64 {
    file.segments
        .iter()
        .filter(|segment| segment.state == NzbSegmentState::Failed)
        .map(|segment| segment.bytes.get())
        .sum()
}

#[tokio::test]
async fn count_paths_and_damage_agree_with_the_whole_nzb() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let import = database
        .add_nzb_import(release("one", "a1"))
        .await
        .expect("import");
    let other = database
        .add_nzb_import(release("two", "b2"))
        .await
        .expect("import");
    let files = database.list_nzb_files(import.id).await.expect("files");
    let strangers = database.list_nzb_files(other.id).await.expect("files");
    for (segment, state, crc32) in [
        (&files[0].segments[0], NzbSegmentState::Failed, None),
        (&files[0].segments[2], NzbSegmentState::Failed, None),
        (&files[1].segments[1], NzbSegmentState::Completed, Some(7)),
        (&strangers[2].segments[0], NzbSegmentState::Failed, None),
    ] {
        database
            .set_nzb_segment_state(segment.id, state, crc32)
            .await
            .expect("segment");
    }
    for file in [&files[2], &files[0], &strangers[1]] {
        database
            .checkpoint_nzb_file_output(file.id, format!("/downloads/{}", file.id))
            .await
            .expect("output");
    }

    let files = database.list_nzb_files(import.id).await.expect("files");
    assert_eq!(database.nzb_file_count(import.id).await.expect("count"), 3);
    let expected: Vec<_> = files
        .iter()
        .filter_map(|file| Some((file.id, file.output_path.clone()?)))
        .collect();
    assert_eq!(expected.len(), 2);
    let paths = database.nzb_output_paths(import.id).await.expect("paths");
    assert_eq!(paths, expected);
    let expected: Vec<_> = files
        .iter()
        .map(|file| NzbFileDamage {
            id: file.id,
            total_bytes: file.total_bytes.get(),
            refused_bytes: refused(file),
        })
        .collect();
    let damage = database.nzb_file_damage(import.id).await.expect("damage");
    assert_eq!(damage, expected);
    assert_eq!(damage[0].refused_bytes, 400);

    let gone = rd_core::NzbImportId::new();
    assert_eq!(database.nzb_file_count(gone).await.expect("count"), 0);
    assert!(
        database
            .nzb_file_damage(gone)
            .await
            .expect("read")
            .is_empty()
    );
}

/// Another package's files count by their exact name, once per folder; the asking package's own
/// and a package without a folder do not.
#[tokio::test]
async fn files_of_other_packages_are_found_by_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let mut packages = Vec::new();
    for (destination, names) in [
        ("/downloads/set", ["one.rar", "two.rar"]),
        ("/downloads/set", ["one.rar", "other.rar"]),
        ("/downloads/set", ["one.rar", "Two.rar"]),
        ("/elsewhere", ["two.rar", "other.rar"]),
        ("", ["one.rar", "two.rar"]),
    ] {
        let package = PackageId::new();
        database
            .create_package(NewPackage {
                id: package,
                name: "set".to_owned(),
                destination: destination.to_owned(),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        for name in names {
            database
                .create_download(NewDownload {
                    id: DownloadId::new(),
                    package_id: package,
                    source: super::probe_url(),
                    file_name: name.to_owned(),
                    total_bytes: None,
                    expected_checksum: None,
                    account_id: None,
                    proxy_profile_id: None,
                    auth_profile: rd_core::AuthProfileSelection::Auto,
                    initial_state: DownloadState::Paused,
                    kind: DownloadKind::Http,
                    media: None,
                    replay: None,
                    remote_credential_id: None,
                    mirror_group: None,
                    enrichment: Vec::new(),
                    secret_fragment: None,
                })
                .await
                .expect("download");
        }
        packages.push(package);
    }
    let names = ["one.rar".to_owned(), "two.rar".to_owned()];
    let mut found = database
        .files_named_elsewhere(&names, packages[0])
        .await
        .expect("files");
    found.sort();
    let expected = [("/downloads/set", "one.rar"), ("/elsewhere", "two.rar")]
        .map(|(folder, name)| (folder.to_owned(), name.to_owned()));
    assert_eq!(found, expected);
}
