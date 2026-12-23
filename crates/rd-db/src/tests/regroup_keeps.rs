//! What a regroup leaves where it is (RD-1630-07): a link somebody moved by hand, and one a
//! LinkFilter rule put into a package, also when that package's name was derived.

use rd_core::{BatchId, CollectorPackageId, IngressSource, LinkCandidate, LinkFilterAction};

use super::link_filters::{create, hide};
use crate::{Database, MoveTarget, NewCollectorBatch, NewLinkFilterRule};

const PART_1: &str = "https://ddownload.com/aaa111bbb/Movie.part1.rar";
const PART_2: &str = "https://ddownload.com/aaa222bbb/Movie.part2.rar";
const NOTES: &str = "https://ddownload.com/aaa333bbb/release.nfo";
/// Two addresses that name no file until their check.
const NAMELESS_1: &str = "https://ddownload.com/aaa444bbb/entry";
const NAMELESS_2: &str = "https://ddownload.com/aaa555bbb/entry";

async fn paste(database: &Database, urls: &[&str]) -> (BatchId, Vec<LinkCandidate>) {
    let (batch, _, candidates) = database
        .add_collector_batch(NewCollectorBatch {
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
        })
        .await
        .expect("batch");
    (batch.id, candidates)
}

/// The rule "every .nfo belongs into `package`".
async fn nfo_belongs_into(database: &Database, package: &str) {
    create(
        database,
        NewLinkFilterRule {
            action: LinkFilterAction::Route,
            package_name: Some(package.to_owned()),
            ..hide("Info files", "*.nfo")
        },
    )
    .await;
}

async fn check(database: &Database, candidate: &LinkCandidate, name: &str) {
    database
        .record_candidate_check(
            candidate.id,
            Some(rd_core::LinkCheckResult {
                url: candidate.url.clone(),
                status: rd_core::LinkStatus::Online,
                file_name: Some(name.to_owned()),
                size: None,
                media: None,
            }),
            None,
            false,
            None,
        )
        .await
        .expect("record");
}

async fn regroup(database: &Database, batch: BatchId) {
    database
        .regroup_collector_batches(vec![batch])
        .await
        .expect("regroup");
}

/// The id and the name of the package the link `url` is in.
async fn package_of(database: &Database, url: &str) -> (CollectorPackageId, String) {
    let candidate = database
        .list_candidates()
        .await
        .expect("candidates")
        .into_iter()
        .find(|candidate| candidate.url.as_str() == url)
        .expect("the link");
    let package = database
        .get_collector_package(candidate.package_id.expect("package"))
        .await
        .expect("read")
        .expect("package");
    (package.id, package.name)
}

fn by_url<'a>(candidates: &'a [LinkCandidate], url: &str) -> &'a LinkCandidate {
    candidates
        .iter()
        .find(|candidate| candidate.url.as_str() == url)
        .expect("the link")
}

#[tokio::test]
async fn a_link_moved_by_hand_stays_in_its_package() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    let (batch, candidates) = paste(&database, &[PART_1, PART_2, NOTES]).await;
    let (movie, name) = package_of(&database, PART_1).await;
    assert_eq!(name, "Movie");
    assert_ne!(
        package_of(&database, NOTES).await.0,
        movie,
        "apart at intake"
    );
    database
        .move_candidates(
            vec![by_url(&candidates, NOTES).id],
            MoveTarget::Existing(movie),
        )
        .await
        .expect("move");

    regroup(&database, batch).await;

    assert_eq!(package_of(&database, NOTES).await.0, movie);
    assert_eq!(package_of(&database, PART_2).await.0, movie);
    let packages = database.list_collector_packages().await.expect("packages");
    assert_eq!(packages.len(), 1);
}

/// The package keeps what it holds when the check only reveals its name: the link moved into it
/// is not left behind under the old one.
#[tokio::test]
async fn a_package_that_gets_its_name_keeps_the_link_moved_into_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    let (batch, candidates) = paste(&database, &[NAMELESS_1, NAMELESS_2, NOTES]).await;
    // One package for the three; the notes go out and come back by hand.
    let (package, _) = package_of(&database, NAMELESS_1).await;
    let notes = by_url(&candidates, NOTES).id;
    database
        .move_candidates(
            vec![notes],
            MoveTarget::New {
                name: "Aside".to_owned(),
            },
        )
        .await
        .expect("move");
    database
        .move_candidates(vec![notes], MoveTarget::Existing(package))
        .await
        .expect("move back");
    check(
        &database,
        by_url(&candidates, NAMELESS_1),
        "Movie.part1.rar",
    )
    .await;
    check(
        &database,
        by_url(&candidates, NAMELESS_2),
        "Movie.part2.rar",
    )
    .await;

    regroup(&database, batch).await;

    for url in [NAMELESS_1, NAMELESS_2, NOTES] {
        assert_eq!(
            package_of(&database, url).await,
            (package, "Movie".to_owned()),
            "{url}"
        );
    }
}

/// A package whose own links go two ways has no new name; the moved link keeps it as it is.
#[tokio::test]
async fn a_package_that_falls_apart_keeps_the_link_moved_into_it_alone() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    let (batch, candidates) = paste(&database, &[NAMELESS_1, NAMELESS_2, PART_1]).await;
    let (package, name) = package_of(&database, NAMELESS_1).await;
    database
        .move_candidates(
            vec![by_url(&candidates, PART_1).id],
            MoveTarget::Existing(package),
        )
        .await
        .expect("move");
    check(&database, by_url(&candidates, NAMELESS_1), "One.part1.rar").await;
    check(&database, by_url(&candidates, NAMELESS_2), "Two.part1.rar").await;

    regroup(&database, batch).await;

    assert_eq!(package_of(&database, PART_1).await, (package, name));
    assert_eq!(package_of(&database, NAMELESS_1).await.1, "One");
    assert_eq!(package_of(&database, NAMELESS_2).await.1, "Two");
}

/// The rule's package has the name an archive set in the same paste derives: the two are one
/// package at intake, and the regroup took the rule's link out of it again.
#[tokio::test]
async fn a_link_a_rule_filed_at_intake_stays_in_the_rules_package() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    nfo_belongs_into(&database, "Movie").await;
    let (batch, _) = paste(&database, &[PART_1, PART_2, NOTES]).await;
    let (movie, _) = package_of(&database, PART_1).await;
    assert_eq!(package_of(&database, NOTES).await.0, movie);

    regroup(&database, batch).await;

    assert_eq!(
        package_of(&database, NOTES).await,
        (movie, "Movie".to_owned())
    );
}

/// The same for a rule applied to links that are listed already, and the package keeps the name
/// the rule states even when its other links turn out to be something else.
#[tokio::test]
async fn a_link_an_applied_rule_filed_stays_in_the_rules_package() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    let (batch, candidates) = paste(&database, &[PART_1, PART_2, NOTES]).await;
    nfo_belongs_into(&database, "Movie").await;
    let outcome = database.apply_link_filters().await.expect("apply");
    assert_eq!(outcome.routed, 1);
    regroup(&database, batch).await;
    let (movie, _) = package_of(&database, PART_1).await;
    assert_eq!(
        package_of(&database, NOTES).await,
        (movie, "Movie".to_owned())
    );

    check(&database, by_url(&candidates, PART_1), "Other.part1.rar").await;
    check(&database, by_url(&candidates, PART_2), "Other.part2.rar").await;
    regroup(&database, batch).await;
    assert_eq!(
        package_of(&database, NOTES).await,
        (movie, "Movie".to_owned())
    );
    assert_eq!(package_of(&database, PART_1).await.1, "Other");
}
