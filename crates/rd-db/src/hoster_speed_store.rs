//! How fast each hoster delivers, per UTC day (RD-1750-02).
//!
//! See `migrations/0168_hoster_speed.sql` for the table. The scheduler measures in memory and
//! hands its figures over in one batch per flush, which is one transaction here.

use anyhow::{Context, Result};
use rd_core::{Date, Timestamp};
use sqlx::{Connection, FromRow, SqliteConnection, SqlitePool};

/// The row that stands for every download together.
pub const EVERY_HOSTER: &str = "*";
/// The row of every address no plugin and no account's catalogue names.
pub const OTHER_ADDRESSES: &str = "other";

/// What was measured for one hoster and one delivering service.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HosterSpeedFigures {
    /// A known hoster's domain, [`OTHER_ADDRESSES`] or [`EVERY_HOSTER`].
    pub hoster: String,
    /// The slug of the service that fetched the files in the hoster's place; empty without one.
    pub via: String,
    pub bytes: u64,
    /// Time in which at least one file was downloading.
    pub active_ms: u64,
    /// The highest speed over a few seconds.
    pub peak_bytes_per_second: u64,
    /// What every download together loaded in `active_ms`.
    pub line_bytes: u64,
    /// The part of `active_ms` in which a speed limit of rDownloader applied.
    pub limited_ms: u64,
    /// The part of `active_ms` in which that limit was nearly used up.
    pub braked_ms: u64,
}

fn stored(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Adds one flush of figures to the rows of the day `now` falls on.
pub(crate) async fn record(
    connection: &mut SqliteConnection,
    figures: &[HosterSpeedFigures],
    now: Timestamp,
) -> Result<()> {
    let day = Date::from_jiff(now.date()).to_string();
    let mut tx = connection.begin().await?;
    for figure in figures {
        sqlx::query(
            "INSERT INTO hoster_speed \
               (day, hoster, via, bytes, active_ms, peak_bytes_per_second, line_bytes, \
                limited_ms, braked_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(day, hoster, via) DO UPDATE SET \
               bytes = bytes + excluded.bytes, \
               active_ms = active_ms + excluded.active_ms, \
               peak_bytes_per_second = \
                 MAX(peak_bytes_per_second, excluded.peak_bytes_per_second), \
               line_bytes = line_bytes + excluded.line_bytes, \
               limited_ms = limited_ms + excluded.limited_ms, \
               braked_ms = braked_ms + excluded.braked_ms",
        )
        .bind(&day)
        .bind(&figure.hoster)
        .bind(&figure.via)
        .bind(stored(figure.bytes))
        .bind(stored(figure.active_ms))
        .bind(stored(figure.peak_bytes_per_second))
        .bind(stored(figure.line_bytes))
        .bind(stored(figure.limited_ms))
        .bind(stored(figure.braked_ms))
        .execute(&mut *tx)
        .await
        .context("record hoster speed")?;
    }
    tx.commit().await?;
    Ok(())
}

#[derive(FromRow)]
struct SpeedRow {
    hoster: String,
    via: String,
    bytes: i64,
    active_ms: i64,
    peak_bytes_per_second: i64,
    line_bytes: i64,
    limited_ms: i64,
    braked_ms: i64,
}

/// The figures from the UTC day `since` on, one entry per hoster and service, most bytes first.
pub(crate) async fn list(
    pool: &SqlitePool,
    since: jiff::civil::Date,
) -> Result<Vec<HosterSpeedFigures>> {
    let rows = sqlx::query_as::<_, SpeedRow>(
        "SELECT hoster, via, SUM(bytes) AS bytes, SUM(active_ms) AS active_ms, \
           MAX(peak_bytes_per_second) AS peak_bytes_per_second, SUM(line_bytes) AS line_bytes, \
           SUM(limited_ms) AS limited_ms, SUM(braked_ms) AS braked_ms \
         FROM hoster_speed WHERE day >= ? \
         GROUP BY hoster, via ORDER BY SUM(bytes) DESC, hoster, via",
    )
    .bind(Date::from_jiff(since).to_string())
    .fetch_all(pool)
    .await
    .context("list hoster speed")?;
    let figure = |value: i64| u64::try_from(value).unwrap_or(0);
    Ok(rows
        .into_iter()
        .map(|row| HosterSpeedFigures {
            hoster: row.hoster,
            via: row.via,
            bytes: figure(row.bytes),
            active_ms: figure(row.active_ms),
            peak_bytes_per_second: figure(row.peak_bytes_per_second),
            line_bytes: figure(row.line_bytes),
            limited_ms: figure(row.limited_ms),
            braked_ms: figure(row.braked_ms),
        })
        .collect())
}

/// Deletes at most `limit` rows of days before `day` (`YYYY-MM-DD`); part of the retention sweep.
pub(crate) async fn prune(connection: &mut SqliteConnection, day: &str, limit: u64) -> Result<u64> {
    Ok(sqlx::query(
        "DELETE FROM hoster_speed WHERE (day, hoster, via) IN \
         (SELECT day, hoster, via FROM hoster_speed WHERE day < ? ORDER BY day LIMIT ?)",
    )
    .bind(day)
    .bind(stored(limit))
    .execute(connection)
    .await
    .context("delete expired hoster speed")?
    .rows_affected())
}

#[cfg(test)]
#[path = "hoster_speed_store_tests.rs"]
mod tests;
