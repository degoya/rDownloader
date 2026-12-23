//! RD-1640-03: NZB links of one LinkGrabber package, each with an archive password of its own in
//! its name. Every import gets the password its link names, whichever way the link is queued; the
//! package's password is for the links that name none.

use std::collections::BTreeMap;

use axum::{Router, extract::Path, http::StatusCode, routing::get};
use rd_core::{CollectorPackageId, LinkCandidate};
use serde_json::json;

use crate::common::{Harness, parked_harness, post_json};

/// An NZB of its own for every address; `inside-…` names a password inside the document.
async fn document(Path(name): Path<String>) -> ([(&'static str, &'static str); 1], String) {
    let own = name
        .strip_prefix("inside-")
        .map_or_else(String::new, |own| {
            format!(r#"<head><meta type="password">{own}</meta></head>"#)
        });
    let body = format!(
        r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">{own}
  <file poster="tester" subject="{name}.bin">
    <groups><group>alt.binaries.test</group></groups>
    <segments><segment bytes="42" number="1">{name}@example</segment></segments>
  </file>
</nzb>"#
    );
    ([("content-type", "application/x-nzb")], body)
}

struct Grabber {
    harness: Harness,
    server: rd_testkit::TestServer,
    _directory: tempfile::TempDir,
}

impl Grabber {
    async fn start() -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let app = Router::new().route("/{name}", get(document));
        Self {
            harness: parked_harness(directory.path()).await,
            server: rd_testkit::serve(app).await,
            _directory: directory,
        }
    }

    /// One LinkGrabber package of the NZB links `(address, name)`.
    async fn package(
        &self,
        links: &[(&str, &str)],
        password: Option<&str>,
    ) -> (CollectorPackageId, Vec<LinkCandidate>) {
        let nothing = || vec![None; links.len()];
        let address = |path: &str| format!("http://{}/{path}", self.server.addr());
        let intake = rd_db::NewCollectorBatch {
            package_hints: Vec::new(),
            mirror_hints: Vec::new(),
            source: rd_core::IngressSource::Manual,
            source_label: None,
            package_name: Some("Collected".to_owned()),
            password: password.map(str::to_owned),
            passwords: nothing(),
            category_id: None,
            priority: None,
            providers: vec![Some(rd_core::NZB_PROVIDER.to_owned()); links.len()],
            file_names: links.iter().map(|link| Some(link.1.to_owned())).collect(),
            sizes: vec![None; links.len()],
            requests: vec![None; links.len()],
            body_refs: nothing(),
            urls: links
                .iter()
                .map(|link| address(link.0).parse().expect("url"))
                .collect(),
            auto_check: false,
            source_attributes: Vec::new(),
        };
        let added = self.harness.database.add_collector_batch(intake).await;
        let (_, packages, candidates) = added.expect("batch");
        assert_eq!(packages.len(), 1, "{packages:?}");
        (packages[0].id, candidates)
    }

    async fn enqueue(&self, package: CollectorPackageId) {
        let (status, answer) = post_json(
            &self.harness.router,
            "/api/v1/collector/packages/enqueue",
            json!({ "ids": [package], "paused": true }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    /// Every queue package with its archive password.
    async fn queued(&self) -> BTreeMap<String, Option<String>> {
        let packages = self.harness.database.list_packages_with_passwords().await;
        packages
            .expect("packages")
            .into_iter()
            .map(|package| (package.name, package.password))
            .collect()
    }
}

fn expected(rows: &[(&str, &str)]) -> BTreeMap<String, Option<String>> {
    rows.iter()
        .map(|(name, password)| ((*name).to_owned(), Some((*password).to_owned())))
        .collect()
}

#[tokio::test]
async fn three_nzb_links_of_one_package_keep_three_passwords() {
    let grabber = Grabber::start().await;
    let links = [
        ("a", "Show.A{{one}}.nzb"),
        ("b", "Show.B{{two}}.nzb"),
        ("c", "Show.C{{three}}.nzb"),
        // No marker: the document's own password, not one of its neighbours'.
        ("inside-own", "Show.D.nzb"),
    ];
    let (package, _) = grabber.package(&links, None).await;
    grabber.enqueue(package).await;
    let rows = [
        ("Show.A", "one"),
        ("Show.B", "two"),
        ("Show.C", "three"),
        ("Show.D", "own"),
    ];
    assert_eq!(grabber.queued().await, expected(&rows));
}

#[tokio::test]
async fn a_password_given_for_the_package_is_for_the_links_that_name_none() {
    let grabber = Grabber::start().await;
    let links = [
        ("a", "Show.A{{given}}.nzb"),
        ("b", "Show.B{{two}}.nzb"),
        ("c", "Show.C.nzb"),
    ];
    let (package, _) = grabber.package(&links, Some("given")).await;
    grabber.enqueue(package).await;
    let rows = [("Show.A", "given"), ("Show.B", "two"), ("Show.C", "given")];
    assert_eq!(grabber.queued().await, expected(&rows));
}

/// Queued alone or moved into another package first, a link takes its password along — also the
/// one that equals the password of the package it leaves.
#[tokio::test]
async fn a_link_queued_alone_or_moved_takes_its_password_along() {
    let grabber = Grabber::start().await;
    let links = [("a", "Show.A{{given}}.nzb"), ("b", "Show.B{{two}}.nzb")];
    let (_, first) = grabber.package(&links, Some("given")).await;
    let (other, _) = grabber.package(&[("c", "Show.C.nzb")], Some("other")).await;

    let uri = format!("/api/v1/collector/candidates/{}/enqueue", first[0].id);
    let (status, answer) = post_json(&grabber.harness.router, &uri, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let target = rd_db::MoveTarget::Existing(other);
    let database = &grabber.harness.database;
    let moved = database.move_candidates(vec![first[1].id], target).await;
    assert_eq!(moved.expect("move").id, other);
    grabber.enqueue(other).await;

    let rows = [("Show.A", "given"), ("Show.B", "two"), ("Show.C", "other")];
    assert_eq!(grabber.queued().await, expected(&rows));
}
