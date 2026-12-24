//! What a search over a long history costs, the whole one and the one that reads shortened
//! addresses (RD-1650-28). Prints both times and asserts none:
//!
//! `cargo nextest run -p rd-db --test database --run-ignored only --no-capture
//! -E 'test(history_search_cost)'`

use std::time::Instant;

use rd_db::HistoryQuery;
use sqlx::{Connection, SqliteConnection};

use crate::fixtures::open;

const ROWS: u64 = 20_000;

#[tokio::test]
#[ignore = "a measurement over 20,000 rows, run by hand"]
async fn a_search_over_twenty_thousand_entries() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = open(directory.path()).await;
    let address = format!("sqlite://{}", database.path().display());
    let mut connection = SqliteConnection::connect(&address).await.expect("open");
    sqlx::query(
        "WITH RECURSIVE rows(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM rows WHERE n < ?) \
         INSERT INTO download_history (package_id, name, kind, destination, total_bytes, \
         file_count, sources_json, outcome, created_at, finished_at) \
         SELECT printf('package-%d', n), printf('Package %d', n), 'http', '/srv/x', 1, 2, \
         json_array(printf('https://files.example/rd1650/%d/part1.rar?k=%d', n, n), \
         printf('https://hoster.example/file/rd1650%d', n)), 'completed', \
         '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z' FROM rows",
    )
    .bind(i64::try_from(ROWS).expect("count"))
    .execute(&mut connection)
    .await
    .expect("rows");

    // Every row holds the first term in a part that is left out, the second in one that stays.
    for (term, short) in [("rd1650", 0), ("part1.rar", ROWS), ("nowhere", 0)] {
        for whole in [true, false] {
            let query = HistoryQuery {
                search: Some(term.to_owned()),
                search_whole_addresses: whole,
                limit: Some(50),
                ..HistoryQuery::default()
            };
            let started = Instant::now();
            let page = database.list_download_history(&query).await;
            let took = started.elapsed();
            let total = page.expect("history").total;
            let search = if whole { "whole" } else { "reader" };
            println!("{term:>10} {search:>6}: {took:?}, {total} of {ROWS}");
            let expected = if whole && term == "rd1650" {
                ROWS
            } else {
                short
            };
            assert_eq!(total, expected, "{term} {search}");
        }
    }
}
