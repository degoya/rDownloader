//! A regroup that reads each table once writes what the one before it wrote (RD-1650-16).
//!
//! Mixed batches -- archive sets in either case, loose files, containers, playlists, mirrors,
//! links moved by hand or by a rule, packages with a level, a script, a password -- are regrouped
//! twice from the same bytes: by the service, and in a copy of the file by [`reference`], the
//! regroup as it was.

use std::{collections::HashSet, path::Path, time::Duration};

use rd_core::{BatchId, IngressSource};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

use crate::{CollectorPackageChange, Database, NewCollectorBatch};

#[path = "regroup_same/reference.rs"]
mod reference;

const LINKS: usize = 80;
const PACKAGES: usize = 14;

/// Names that fall into archive sets, loose files and containers, some in another case and some
/// of a package that is there already.
const NAMES: &[Option<&str>] = &[
    Some("Movie.part1.rar"),
    Some("Movie.part2.rar"),
    Some("movie.part3.rar"),
    Some("Movie"),
    Some("Show.S01E01.1080p.German.mkv"),
    Some("Show.S01E02.1080p.mkv"),
    Some("Album.zip"),
    Some("Other.rar"),
    Some("OTHER.r00"),
    Some("Release.nzb"),
    Some("Release"),
    Some("Set {{secret}}.part1.rar"),
    None,
];
const PACKAGE_NAMES: &[&str] = &[
    "Movie",
    "MOVIE",
    "Show",
    "one.example",
    "Album",
    "Release",
    "First List",
    "Unrelated",
    "Set",
];

/// A small generator with a fixed start, so a failing round is the same round again.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((self.0 >> 33) % (limit as u64)).expect("small")
    }

    fn one_in(&mut self, chance: usize) -> bool {
        self.below(chance) == 0
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }
}

async fn connect(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(true),
    )
    .await
    .expect("connection")
}

async fn paste(database: &Database, host: &str, links: usize) -> BatchId {
    let urls: Vec<url::Url> = (0..links)
        .map(|index| {
            format!("https://{host}/{index}/entry")
                .parse()
                .expect("URL")
        })
        .collect();
    let (batch, ..) = database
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
            providers: vec![None; links],
            urls,
            file_names: Vec::new(),
            sizes: Vec::new(),
            requests: Vec::new(),
            body_refs: Vec::new(),
            auto_check: false,
            source_attributes: Vec::new(),
        })
        .await
        .expect("batch");
    batch.id
}

/// Fresh packages for the two batches, and every link somewhere among them with facts of its own.
async fn shuffle(connection: &mut SqliteConnection, batches: [BatchId; 2], dice: &mut Dice) {
    let mut tx = connection.begin().await.expect("transaction");
    sqlx::query("DELETE FROM collector_mirror_separations")
        .execute(&mut *tx)
        .await
        .expect("clear");
    sqlx::query("DELETE FROM collector_packages")
        .execute(&mut *tx)
        .await
        .expect("clear");
    let mut packages = Vec::new();
    for position in 1..=PACKAGES {
        let id = rd_core::CollectorPackageId::new().to_string();
        let stated = dice.one_in(6);
        sqlx::query(
            "INSERT INTO collector_packages (id, batch_id, name, auto_named, priority, \
             priority_chosen, position, postprocess_level, script, password_ref, created_at, \
             updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(batches[usize::from(dice.one_in(5))].to_string())
        .bind(*dice.pick(PACKAGE_NAMES))
        .bind(i64::from(!stated))
        .bind(i64::try_from(dice.below(3)).expect("small") - 1)
        .bind(i64::from(dice.one_in(2)))
        .bind(i64::try_from(position).expect("small"))
        .bind(dice.one_in(3).then_some("unpack"))
        .bind(dice.one_in(3).then_some("tidy.sh"))
        .bind(dice.one_in(2).then(|| format!("vault://test/{id}")))
        .bind(rd_core::Timestamp::now())
        .bind(rd_core::Timestamp::now())
        .execute(&mut *tx)
        .await
        .expect("package");
        packages.push(id);
    }
    let links: Vec<String> = sqlx::query_scalar("SELECT id FROM link_candidates ORDER BY id")
        .fetch_all(&mut *tx)
        .await
        .expect("links");
    for (position, link) in links.iter().enumerate() {
        let container = dice.one_in(8);
        let playlist = dice.one_in(6).then(|| {
            let title = *dice.pick(&["First List", " Second List "]);
            serde_json::json!({ "playlist_title": title }).to_string()
        });
        sqlx::query(
            "UPDATE link_candidates SET package_id = ?, position = ?, state = ?, file_name = ?, \
             file_name_declared = ?, provider = ?, size = ?, media_json = ?, package_set_by = ?, \
             mirror_declared = ?, mirror_pinned = ?, mirror_group = NULL, mirror_source = NULL, \
             mirror_selected = 0, mirror_quality = NULL, mirror_language = NULL WHERE id = ?",
        )
        .bind(dice.pick(&packages))
        .bind(i64::try_from(position).expect("small") + 1)
        .bind(*dice.pick(&[
            "online",
            "online",
            "online",
            "offline",
            "enqueued",
            "resolving",
        ]))
        .bind(*dice.pick(NAMES))
        .bind(i64::from(!dice.one_in(3)))
        .bind(if container {
            rd_core::NZB_PROVIDER
        } else {
            "direct"
        })
        .bind(*dice.pick(&[None, Some(1_000_i64), Some(1_005), Some(9_000)]))
        .bind(playlist)
        .bind(*dice.pick(&[None, None, None, None, None, Some("hand"), Some("rule")]))
        .bind(dice.one_in(9).then_some("page"))
        .bind(i64::from(dice.one_in(9)))
        .bind(link)
        .execute(&mut *tx)
        .await
        .expect("link");
    }
    for _ in 0..6 {
        let (left, right) = (dice.pick(&links), dice.pick(&links));
        if left < right {
            sqlx::query(
                "INSERT OR IGNORE INTO collector_mirror_separations \
                 (left_id, right_id, created_at) VALUES (?, ?, ?)",
            )
            .bind(left)
            .bind(right)
            .bind(rd_core::Timestamp::now())
            .execute(&mut *tx)
            .await
            .expect("separation");
        }
    }
    tx.commit().await.expect("commit");
}

/// Everything a regroup may change, one line per package and one per link. A package that was not
/// there before has an id of its own in either file and goes by its place in the list.
async fn picture(connection: &mut SqliteConnection, before: &HashSet<String>) -> Vec<String> {
    let packages: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT id, position, json_array(batch_id, name, auto_named, category_id, priority, \
         priority_chosen, position, postprocess_level, script, password_ref) \
         FROM collector_packages ORDER BY position, id",
    )
    .fetch_all(&mut *connection)
    .await
    .expect("packages");
    let name = |id: &str| {
        packages.iter().find(|package| package.0 == id).map_or_else(
            || id.to_owned(),
            |(id, position, _)| {
                if before.contains(id) {
                    id.clone()
                } else {
                    format!("new at {position}")
                }
            },
        )
    };
    let links: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT id, package_id, json_array(position, state, file_name, package_set_by, \
         mirror_declared, mirror_group, mirror_source, mirror_selected, mirror_pinned, \
         mirror_quality, mirror_language) FROM link_candidates ORDER BY id",
    )
    .fetch_all(&mut *connection)
    .await
    .expect("links");
    let mut lines: Vec<String> = packages
        .iter()
        .map(|(id, _, facts)| format!("package {}: {facts}", name(id)))
        .collect();
    lines.extend(links.iter().map(|(id, package, facts)| {
        let package = package.as_deref().map(&name);
        format!("link {id} in {package:?}: {facts}")
    }));
    lines
}

async fn package_ids(connection: &mut SqliteConnection) -> HashSet<String> {
    sqlx::query_scalar::<_, String>("SELECT id FROM collector_packages")
        .fetch_all(connection)
        .await
        .expect("packages")
        .into_iter()
        .collect()
}

/// The file as the writer left it, under another name.
async fn copy(connection: &mut SqliteConnection, to: &Path) -> SqliteConnection {
    sqlx::query("VACUUM INTO ?")
        .bind(to.to_string_lossy().into_owned())
        .execute(connection)
        .await
        .expect("copy");
    connect(to).await
}

#[tokio::test]
async fn mixed_batches_are_regrouped_as_before_group_for_group() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    let batches = [
        paste(&database, "one.example", LINKS).await,
        paste(&database, "two.example", LINKS / 4).await,
    ];
    let mut raw = connect(&directory.path().join(super::DATABASE_FILE)).await;
    let mut dice = Dice(16);
    let mut made = 0;
    for round in 0..40 {
        shuffle(&mut raw, batches, &mut dice).await;
        let before = package_ids(&mut raw).await;
        let mut old = copy(&mut raw, &directory.path().join(format!("{round}.sqlite3"))).await;

        reference::regroup(&mut old, &batches)
            .await
            .expect("reference");
        database
            .regroup_collector_batches(batches.to_vec())
            .await
            .expect("regroup");

        let expected = picture(&mut old, &before).await;
        assert_eq!(picture(&mut raw, &before).await, expected, "round {round}");
        made += package_ids(&mut raw).await.difference(&before).count();
    }
    assert!(made > 40, "the rounds make packages: {made}");
}

/// The groups are worked out before the writer's turn. A link that is checked or moved in between
/// is regrouped as it is then.
#[tokio::test]
async fn a_change_between_grouping_and_writing_counts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = super::temp_database(directory.path()).await;
    let batches = [
        paste(&database, "one.example", LINKS).await,
        paste(&database, "two.example", LINKS / 4).await,
    ];
    let mut raw = connect(&directory.path().join(super::DATABASE_FILE)).await;
    let mut dice = Dice(50);
    for round in 0..20 {
        shuffle(&mut raw, batches, &mut dice).await;
        let drafts = crate::collector_packages::draft_regroup(&database.readers, &batches)
            .await
            .expect("drafts");
        let place = i64::try_from(dice.below(LINKS)).expect("small") + 1;
        for change in [
            "UPDATE link_candidates SET state = 'online', file_name = 'Late.part1.rar', \
             package_set_by = NULL, media_json = NULL WHERE position = ?",
            "UPDATE link_candidates SET package_set_by = 'hand' WHERE position = ? + 1",
        ] {
            sqlx::query(change)
                .bind(place)
                .execute(&mut raw)
                .await
                .expect("change");
        }
        let before = package_ids(&mut raw).await;
        let mut old = copy(&mut raw, &directory.path().join(format!("{round}.sqlite3"))).await;

        reference::regroup(&mut old, &batches)
            .await
            .expect("reference");
        crate::writer::request(&database.writer, |reply| {
            crate::commands::CollectorIntakeCommand::RegroupBatches {
                batch_ids: batches.to_vec(),
                drafts,
                reply,
            }
        })
        .await
        .expect("regroup");

        let expected = picture(&mut old, &before).await;
        assert_eq!(picture(&mut raw, &before).await, expected, "round {round}");
    }
}

/// How long another write waits while 10,000 links are regrouped. By hand, before and after a
/// change: `cargo nextest run -p rd-db --run-ignored only --no-capture
/// -E 'test(=tests::regroup_same::ten_thousand_links_hold_the_writer)'`.
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn ten_thousand_links_hold_the_writer() {
    const MANY: usize = 10_000;
    for (label, links_per_set) in [
        ("a package per link", 1),
        ("four links per package", 4),
        ("one package", MANY),
    ] {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = super::temp_database(directory.path()).await;
        let batch = paste(&database, "one.example", MANY).await;
        let mut raw = connect(&directory.path().join(super::DATABASE_FILE)).await;
        // What the check would have found: archive sets.
        sqlx::query(
            "UPDATE link_candidates SET size = 1000, file_name = \
             printf('Release.%05d.part%d.rar', (position - 1) / ?, (position - 1) % ? + 1)",
        )
        .bind(i64::try_from(links_per_set).expect("small"))
        .bind(i64::try_from(links_per_set).expect("small"))
        .execute(&mut raw)
        .await
        .expect("names");

        let started = std::time::Instant::now();
        let regroup = database.regroup_collector_batches(vec![batch]);
        tokio::pin!(regroup);
        let mut longest = Duration::ZERO;
        let mut finished = false;
        while !finished {
            let asked = std::time::Instant::now();
            let write =
                database.update_collector_packages(Vec::new(), CollectorPackageChange::default());
            tokio::pin!(write);
            // Both go on side by side; the write is asked for again as soon as it is through.
            loop {
                tokio::select! {
                    biased;
                    result = &mut regroup, if !finished => {
                        result.expect("regroup");
                        finished = true;
                    }
                    result = &mut write => {
                        result.expect("write");
                        break;
                    }
                }
            }
            longest = longest.max(asked.elapsed());
        }
        let packages = package_ids(&mut raw).await.len();
        println!(
            "{label}: {packages} packages, the writer held for at most {longest:?}, \
             the whole regroup {:?}",
            started.elapsed()
        );
    }
}
