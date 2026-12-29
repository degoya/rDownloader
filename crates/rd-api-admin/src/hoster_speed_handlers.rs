//! `GET /api/v1/stats/hosters`: how fast each hoster delivered, and what the figures suggest
//! about a slow one (RD-1750-02).

use axum::extract::State;
use rd_api_core::extract::{Json, Query};
use rd_core::{Date, Timestamp};
use rd_db::{EVERY_HOSTER, HosterSpeedFigures, OTHER_ADDRESSES};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    AppState,
    error::ApiError,
    stats_handlers::{StatsRange, TransferStatsParams},
};

/// The least time measured before anything is said about a hoster, in milliseconds. A minute
/// spans several of the ten-second stretches the highest speed is taken over, and it leaves the
/// slow start of the first connections behind; two small files say nothing about a hoster.
const LEAST_MEASURED_MS: u64 = 60_000;

/// What the figures suggest about a hoster. An indication, never proof: rDownloader sees what
/// arrived here and runs no speed test.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HosterSpeedVerdict {
    /// Less than a minute was measured.
    TooLittle,
    /// A speed limit of rDownloader was nearly used up in at least half of the time.
    OwnLimit,
    /// Nothing else was measured for a minute, so there is nothing to compare with.
    NothingToCompare,
    /// The hoster, or everything loaded beside it, came close to the highest speed seen.
    LineFull,
    /// Clearly slower than the connection has been with others.
    HosterSlower,
}

/// The figures of one hoster, or of all downloads together.
#[derive(Clone, Copy, Debug, Default, Serialize, ToSchema)]
pub struct HosterSpeedValues {
    /// Bytes received.
    pub bytes: u64,
    /// Seconds in which at least one file was downloading, once however many there were.
    pub seconds: u64,
    /// Mean speed over those seconds.
    pub average_bytes_per_second: u64,
    /// Highest speed over ten seconds.
    pub peak_bytes_per_second: u64,
    /// The part of `seconds` in which a speed limit of rDownloader applied.
    pub limited_seconds: u64,
    /// The part of `seconds` in which at least three quarters of that limit were used.
    pub braked_seconds: u64,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct HosterSpeedEntry {
    /// The hoster's domain as a plugin or an account's catalogue names it; `null` for all other
    /// addresses together, whose names are not kept.
    pub hoster: Option<String>,
    /// The provider slug of the service whose account fetched the files, when it was not the
    /// hoster itself.
    pub via: Option<String>,
    #[serde(flatten)]
    pub values: HosterSpeedValues,
    /// What the figures suggest about this hoster; an indication, never proof.
    pub verdict: HosterSpeedVerdict,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct HosterSpeedResponse {
    /// The range asked for.
    pub range: StatsRange,
    /// The first day counted (UTC). Figures are kept per day, so the range `day` is yesterday
    /// and today.
    pub since: Date,
    /// All downloads together, Usenet with them, torrents and recordings without.
    pub overall: HosterSpeedValues,
    /// Most bytes first.
    pub hosters: Vec<HosterSpeedEntry>,
}

/// Speed per hoster over a range, with a careful guess at what holds a slow one back.
///
/// Average, highest speed and volume of every hoster downloads came from, and of all downloads
/// together. Only time in which something was downloading counts. `verdict` compares a hoster
/// with the highest speed seen in the range; it is an indication, not a measurement of the
/// hoster or of the internet connection.
#[utoipa::path(
    get,
    path = "/api/v1/stats/hosters",
    tag = "system",
    params(TransferStatsParams),
    responses((status = 200, body = HosterSpeedResponse))
)]
pub async fn hoster_speed(
    State(state): State<AppState>,
    Query(params): Query<TransferStatsParams>,
) -> Result<Json<HosterSpeedResponse>, ApiError> {
    let since = params.range.since(Timestamp::now()).date();
    let rows = state.database.list_hoster_speed(since).await?;
    Ok(Json(summarise(params.range, Date::from_jiff(since), &rows)))
}

/// Bytes per second over `active_ms`; zero where nothing was measured.
fn average(bytes: u64, active_ms: u64) -> u64 {
    if active_ms == 0 {
        return 0;
    }
    u64::try_from(u128::from(bytes) * 1_000 / u128::from(active_ms)).unwrap_or(u64::MAX)
}

/// The highest speed of a row. Files too short for a ten-second stretch leave none, and then
/// the average is the most that is known.
fn peak(row: &HosterSpeedFigures) -> u64 {
    row.peak_bytes_per_second
        .max(average(row.bytes, row.active_ms))
}

fn values(row: &HosterSpeedFigures) -> HosterSpeedValues {
    HosterSpeedValues {
        bytes: row.bytes,
        seconds: row.active_ms / 1_000,
        average_bytes_per_second: average(row.bytes, row.active_ms),
        peak_bytes_per_second: peak(row),
        limited_seconds: row.limited_ms / 1_000,
        braked_seconds: row.braked_ms / 1_000,
    }
}

/// What the figures of `own` suggest. `overall` is everything together, `compared` whether
/// anything else was measured long enough.
fn verdict(
    own: &HosterSpeedFigures,
    overall: &HosterSpeedFigures,
    compared: bool,
) -> HosterSpeedVerdict {
    let best = peak(overall);
    if own.active_ms < LEAST_MEASURED_MS || best == 0 {
        return HosterSpeedVerdict::TooLittle;
    }
    // Half the time: a limit that held for a moment explains no slow evening, and one that held
    // for most of it explains it whatever the hoster could have done.
    if own.braked_ms.saturating_mul(2) >= own.active_ms {
        return HosterSpeedVerdict::OwnLimit;
    }
    if !compared {
        return HosterSpeedVerdict::NothingToCompare;
    }
    // Three quarters of the best: speeds on one connection differ by that much from hour to hour
    // without anybody braking. The hoster's own highest speed may show it, or what everything
    // together loaded meanwhile: two hosters that share a full connection are each far below
    // the best, and neither is slow.
    let reached = peak(own).max(average(own.line_bytes, own.active_ms));
    if u128::from(reached) * 4 >= u128::from(best) * 3 {
        HosterSpeedVerdict::LineFull
    } else {
        HosterSpeedVerdict::HosterSlower
    }
}

/// Folds the rows into the response shape; pure, so it is tested without a database.
fn summarise(range: StatsRange, since: Date, rows: &[HosterSpeedFigures]) -> HosterSpeedResponse {
    let overall = rows
        .iter()
        .find(|row| row.hoster == EVERY_HOSTER)
        .cloned()
        .unwrap_or_default();
    let hosters: Vec<_> = rows
        .iter()
        .filter(|row| row.hoster != EVERY_HOSTER)
        .collect();
    let entries = hosters
        .iter()
        .enumerate()
        .map(|(index, own)| {
            // Another row, or time of downloads that have no row, which is Usenet.
            let compared = hosters
                .iter()
                .enumerate()
                .any(|(other, row)| other != index && row.active_ms >= LEAST_MEASURED_MS)
                || overall.active_ms.saturating_sub(own.active_ms) >= LEAST_MEASURED_MS;
            HosterSpeedEntry {
                hoster: (own.hoster != OTHER_ADDRESSES).then(|| own.hoster.clone()),
                via: (!own.via.is_empty()).then(|| own.via.clone()),
                values: values(own),
                verdict: verdict(own, &overall, compared),
            }
        })
        .collect();
    HosterSpeedResponse {
        range,
        since,
        overall: values(&overall),
        hosters: entries,
    }
}

#[cfg(test)]
mod tests {
    use rd_core::Date;
    use rd_db::{EVERY_HOSTER, HosterSpeedFigures, OTHER_ADDRESSES};

    use super::{HosterSpeedVerdict as Verdict, StatsRange, summarise};

    /// `seconds` at a steady `rate`, with `line` bytes a second loaded by everything together.
    fn row(hoster: &str, seconds: u64, rate: u64, line: u64) -> HosterSpeedFigures {
        HosterSpeedFigures {
            hoster: hoster.to_owned(),
            via: String::new(),
            bytes: seconds * rate,
            active_ms: seconds * 1_000,
            peak_bytes_per_second: rate,
            line_bytes: seconds * line,
            limited_ms: 0,
            braked_ms: 0,
        }
    }

    fn verdicts(rows: &[HosterSpeedFigures]) -> Vec<Verdict> {
        summarise(StatsRange::Week, Date::default(), rows)
            .hosters
            .iter()
            .map(|entry| entry.verdict)
            .collect()
    }

    /// One after the other: the slow one is slower than the connection has been, the fast one
    /// is what the connection has shown.
    #[test]
    fn a_hoster_far_below_the_best_is_slower_and_one_near_it_fills_the_line() {
        assert_eq!(
            verdicts(&[
                row(EVERY_HOSTER, 240, 100, 100),
                row("fast.example", 60, 100, 100),
                row("near.example", 60, 75, 75),
                row("slow.example", 120, 74, 74),
            ]),
            [Verdict::LineFull, Verdict::LineFull, Verdict::HosterSlower]
        );
    }

    /// Two at once share the connection: neither is blamed for the other's half.
    #[test]
    fn hosters_that_share_a_full_line_are_not_blamed() {
        assert_eq!(
            verdicts(&[
                row(EVERY_HOSTER, 120, 100, 100),
                row("one.example", 120, 50, 100),
                row("two.example", 120, 50, 100),
            ]),
            [Verdict::LineFull, Verdict::LineFull]
        );
    }

    #[test]
    fn a_limit_in_force_for_half_the_time_is_named_before_anybody_else() {
        let mut held = row("held.example", 100, 10, 10);
        held.limited_ms = 100_000;
        held.braked_ms = 50_000;
        let mut wide = row("wide.example", 100, 10, 10);
        // The limit applied all the time and was seldom reached: it held nobody back.
        wide.limited_ms = 100_000;
        wide.braked_ms = 49_999;
        assert_eq!(
            verdicts(&[row(EVERY_HOSTER, 300, 100, 100), held, wide]),
            [Verdict::OwnLimit, Verdict::HosterSlower]
        );
    }

    #[test]
    fn less_than_a_minute_and_a_hoster_alone_are_not_judged() {
        assert_eq!(
            verdicts(&[
                row(EVERY_HOSTER, 119, 100, 100),
                row("long.example", 60, 10, 10),
                row("short.example", 59, 100, 100),
            ]),
            [Verdict::NothingToCompare, Verdict::TooLittle]
        );
        // Usenet has no row, and its time shows in the sum.
        assert_eq!(
            verdicts(&[
                row(EVERY_HOSTER, 120, 100, 100),
                row("long.example", 60, 10, 10),
            ]),
            [Verdict::HosterSlower]
        );
        // A minute in which nothing arrived anywhere says nothing about the hoster.
        assert_eq!(
            verdicts(&[
                row(EVERY_HOSTER, 200, 0, 0),
                row("hangs.example", 100, 0, 0),
            ]),
            [Verdict::TooLittle]
        );
    }

    #[test]
    fn the_answer_names_no_unknown_server_and_who_delivered() {
        let mut service = row("one.example", 90, 10, 10);
        service.via = "service".to_owned();
        // Short files leave no highest speed; the average stands in for it.
        service.peak_bytes_per_second = 0;
        let response = summarise(
            StatsRange::Day,
            Date::default(),
            &[
                row(EVERY_HOSTER, 180, 10, 10),
                service,
                row(OTHER_ADDRESSES, 90, 10, 10),
            ],
        );
        assert_eq!(response.overall.seconds, 180);
        let names: Vec<_> = response
            .hosters
            .iter()
            .map(|entry| (entry.hoster.as_deref(), entry.via.as_deref()))
            .collect();
        assert_eq!(
            names,
            [(Some("one.example"), Some("service")), (None, None)]
        );
        assert_eq!(response.hosters[0].values.average_bytes_per_second, 10);
        assert_eq!(response.hosters[0].values.peak_bytes_per_second, 10);
        assert!(
            summarise(StatsRange::Day, Date::default(), &[])
                .hosters
                .is_empty()
        );
    }
}
