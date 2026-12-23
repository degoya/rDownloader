//! A name no longer carries the archive password (RD-1640-03): whatever gives a package or an
//! import its name, the `{{password}}` marker is taken off and stored for it. A link in the
//! LinkGrabber keeps its marker until it is imported or queued.

use rd_core::{CollectorPackageId, DownloadId, IngressSource, LinkCandidate, PackageId};

use super::{dropped_nzb, temp_database};
use crate::{
    CollectorPackageChange, Database, MoveTarget, NewCollectorBatch, NewDownload, NewPackage,
    PackageChange,
};

async fn database(directory: &std::path::Path) -> Database {
    let database = temp_database(directory).await;
    database
        .install_file_vault(directory.join("vault"))
        .await
        .expect("vault");
    database
}

fn batch(urls: &[&str]) -> NewCollectorBatch {
    NewCollectorBatch {
        package_hints: Vec::new(),
        mirror_hints: Vec::new(),
        source: IngressSource::Manual,
        source_label: None,
        package_name: None,
        password: None,
        passwords: Vec::new(),
        category_id: None,
        priority: None,
        providers: vec![None; urls.len()],
        urls: urls.iter().map(|url| url.parse().expect("url")).collect(),
        file_names: Vec::new(),
        sizes: Vec::new(),
        requests: Vec::new(),
        body_refs: Vec::new(),
        auto_check: true,
        source_attributes: Vec::new(),
    }
}

/// The name and the password of the one package `intake` creates, and its links.
async fn taken(
    database: &Database,
    intake: NewCollectorBatch,
) -> (
    CollectorPackageId,
    String,
    Option<String>,
    Vec<LinkCandidate>,
) {
    let (_, packages, candidates) = database.add_collector_batch(intake).await.expect("batch");
    assert_eq!(packages.len(), 1, "{packages:?}");
    let id = packages[0].id;
    let password = database.collector_package_password(id).await.expect("read");
    (id, packages[0].name.clone(), password, candidates)
}

fn some(value: &str) -> Option<String> {
    Some(value.to_owned())
}

#[tokio::test]
async fn a_submission_gives_the_password_of_its_names_to_the_package() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;

    let mut stated = batch(&["https://host.test/1/entry"]);
    stated.package_name = some("Stated{{one}}");
    let (_, name, password, _) = taken(&database, stated).await;
    assert_eq!((name.as_str(), password), ("Stated", some("one")));

    let mut hinted = batch(&["https://host.test/2/entry"]);
    hinted.package_hints = vec![some("Folder{{two}}")];
    let (_, name, password, _) = taken(&database, hinted).await;
    assert_eq!((name.as_str(), password), ("Folder", some("two")));

    let mut declared = batch(&["https://host.test/3/entry"]);
    declared.file_names = vec![some("Movie{{three}}.part1.rar")];
    let (_, name, password, links) = taken(&database, declared).await;
    assert_eq!((name.as_str(), password), ("Movie", some("three")));
    let kept = Some("Movie{{three}}.part1.rar");
    assert_eq!(links[0].file_name.as_deref(), kept);

    let addressed = batch(&["https://host.test/4/Show%7B%7Bfour%7D%7D.part1.rar"]);
    let (_, name, password, links) = taken(&database, addressed).await;
    assert_eq!((name.as_str(), password), ("Show", some("four")));
    let kept = Some("Show{{four}}.part1.rar");
    assert_eq!(links[0].file_name.as_deref(), kept);

    let address = "magnet:?xt=urn:btih:0123&dn=Disc%7B%7Bfive%7D%7D";
    let mut magnet = batch(&[address]);
    magnet.package_name = some("Disc");
    let (_, _, password, links) = taken(&database, magnet).await;
    assert_eq!(password, some("five"));
    assert_eq!(links[0].url.as_str(), address);
}

/// Several links of one package with passwords of their own: none is the package's, every link
/// keeps its own, and the package is named and grouped without them.
#[tokio::test]
async fn links_with_different_passwords_each_keep_their_own() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let names = [
        "Show.A{{one}}.nzb",
        "Show.B{{two}}.nzb",
        "Show.C{{three}}.nzb",
    ];
    let stated = |path: &str| {
        let urls = [1, 2, 3].map(|index| format!("https://host.test/{path}/{index}"));
        let mut intake = batch(&urls.each_ref().map(String::as_str));
        intake.package_name = some("Show");
        intake.file_names = names.map(some).to_vec();
        intake
    };
    let named = |links: &[LinkCandidate]| -> Vec<Option<String>> {
        links.iter().map(|link| link.file_name.clone()).collect()
    };

    let (_, name, password, links) = taken(&database, stated("none")).await;
    assert_eq!((name.as_str(), password), ("Show", None));
    assert_eq!(named(&links), names.map(some));

    let mut given = stated("given");
    given.password = some("one");
    let (_, _, password, links) = taken(&database, given).await;
    assert_eq!(password, some("one"));
    assert_eq!(named(&links), names.map(some));

    // One of two has a password: it is not the other's, which may name its own inside.
    let mut half = batch(&["https://host.test/half/1", "https://host.test/half/2"]);
    half.package_name = some("Half");
    half.file_names = vec![some("Half.A{{one}}.nzb"), some("Half.B.nzb")];
    let (_, _, password, _) = taken(&database, half).await;
    assert_eq!(password, None);

    // Volumes that all name the same one are one set with that password.
    let mut set = batch(&["https://host.test/set/1", "https://host.test/set/2"]);
    set.file_names = vec![some("Set{{x}}.part1.rar"), some("Set{{x}}.part2.rar")];
    let (_, name, password, _) = taken(&database, set).await;
    assert_eq!((name.as_str(), password), ("Set", some("x")));
}

/// The grouping after the online check names no package after a marker either.
#[tokio::test]
async fn a_regrouped_package_is_named_without_the_marker() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let urls = ["https://host.test/r/1", "https://host.test/r/2"];
    let (_, _, _, links) = taken(&database, batch(&urls)).await;
    for (link, name) in links
        .iter()
        .zip(["Set{{x}}.part1.rar", "Set{{x}}.part2.rar"])
    {
        let checked = rd_core::LinkCheckResult {
            url: link.url.clone(),
            status: rd_core::LinkStatus::Online,
            file_name: some(name),
            size: None,
            media: None,
        };
        database
            .record_candidate_check(link.id, Some(checked), None, false, None)
            .await
            .expect("check");
    }
    database
        .regroup_collector_batches(vec![links[0].batch_id])
        .await
        .expect("regroup");
    let packages = database.list_collector_packages().await.expect("list");
    let names: Vec<&str> = packages.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["Set"]);
}

#[tokio::test]
async fn a_password_given_for_the_package_wins_over_one_in_a_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;

    let mut intake = batch(&["https://host.test/1/entry"]);
    intake.package_name = some("Release{{name}}");
    intake.file_names = vec![some("Release{{file}}.rar")];
    intake.password = some("given");
    let (id, name, password, _) = taken(&database, intake).await;
    assert_eq!((name.as_str(), password), ("Release", some("given")));

    let change = CollectorPackageChange {
        name: some("Renamed{{name}}"),
        password: Some(some("again")),
        ..CollectorPackageChange::default()
    };
    let renamed = database
        .update_collector_packages(vec![id], change)
        .await
        .expect("rename");
    assert_eq!(renamed[0].name, "Renamed");
    assert_eq!(renamed[0].password.as_deref(), Some("again"));
}

/// A name that is nothing but a marker names nothing: the package is called what it would have
/// been without one.
#[tokio::test]
async fn a_name_of_nothing_but_a_marker_leaves_a_usable_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;

    let mut intake = batch(&["https://host.test/1/Movie.part1.rar"]);
    intake.package_name = some("{{only}}");
    let (id, name, password, _) = taken(&database, intake).await;
    assert_eq!((name.as_str(), password), ("Movie", some("only")));

    let change = CollectorPackageChange {
        name: some("{{next}}"),
        ..CollectorPackageChange::default()
    };
    let renamed = database
        .update_collector_packages(vec![id], change)
        .await
        .expect("rename");
    assert_eq!(renamed[0].name, "Movie");
    assert_eq!(renamed[0].password.as_deref(), Some("next"));
}

/// A link's new name keeps its marker as it was written, also where a file name could not hold
/// it; the package's own password is not touched by it.
#[tokio::test]
async fn a_link_renamed_moved_or_checked_keeps_its_own_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;

    let (id, _, _, links) = taken(&database, batch(&["https://host.test/1/entry"])).await;
    let renamed = database
        .set_candidate_file_name(links[0].id, "Ty:ped{{ty:ped}}.rar".to_owned())
        .await
        .expect("rename");
    let kept = Some("Ty_ped{{ty:ped}}.rar");
    assert_eq!(renamed.file_name.as_deref(), kept);
    let password = database.collector_package_password(id).await.expect("read");
    assert_eq!(password, None);

    let target = MoveTarget::New {
        name: "Moved{{moved}}".to_owned(),
    };
    let moved = database
        .move_candidates(vec![links[0].id], target)
        .await
        .expect("move");
    assert_eq!(moved.name, "Moved");
    assert_eq!(moved.password.as_deref(), Some("moved"));
    let row = database.get_candidate(links[0].id).await.expect("read");
    assert_eq!(row.expect("the link").file_name, renamed.file_name);
}

#[tokio::test]
async fn a_queued_package_and_its_file_are_renamed_without_the_marker() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let package = NewPackage {
        id: PackageId::new(),
        name: "Queued".to_owned(),
        destination: directory.path().to_string_lossy().into_owned(),
        category_id: None,
        priority: None,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let id = database.create_package(package).await.expect("package").id;
    let download = NewDownload {
        id: DownloadId::new(),
        package_id: id,
        source: "https://host.test/1".parse().expect("url"),
        file_name: "download.bin".to_owned(),
        total_bytes: None,
        expected_checksum: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::Auto,
        initial_state: rd_core::DownloadState::Paused,
        kind: rd_core::DownloadKind::Http,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        enrichment: Vec::new(),
        secret_fragment: None,
    };
    let file = database.create_download(download).await.expect("download");

    let renamed = database
        .rename_download(file.id, "Movie{{file:1}}.rar".to_owned())
        .await
        .expect("rename");
    assert_eq!(renamed.file_name, "Movie.rar");
    // As written, also where a file name could not hold it.
    let password = database.package_password(id).await.expect("read");
    assert_eq!(password, some("file:1"));

    for (name, stored, password) in [
        ("Renamed{{name}}", "Renamed", "name"),
        ("{{only}}", "Renamed", "only"),
    ] {
        let change = PackageChange {
            name: some(name),
            ..PackageChange::default()
        };
        let updated = database.update_packages(vec![id], change).await;
        let updated = updated.expect("rename");
        assert_eq!(updated[0].name, stored, "{name}");
        assert_eq!(updated[0].password.as_deref(), Some(password), "{name}");
    }

    // A file's name does not replace the password the package has.
    let renamed = database
        .rename_download(file.id, "Other{{other}}.rar".to_owned())
        .await
        .expect("rename");
    assert_eq!(renamed.file_name, "Other.rar");
    let password = database.package_password(id).await.expect("read");
    assert_eq!(password, some("only"));
}

#[tokio::test]
async fn an_import_is_named_without_the_marker() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let import = dropped_nzb(
        "Release{{nzb}}.nzb",
        &"a1".repeat(32),
        None,
        IngressSource::Manual,
        None,
    );
    let added = database.add_nzb_import(import).await.expect("import");
    assert_eq!(added.name, "Release.nzb");
    assert_eq!(added.password.as_deref(), Some("nzb"));
}
