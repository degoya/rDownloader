//! The text search of the history: over names, and over the source addresses in the form the
//! caller is answered them (RD-1650-28).

use anyhow::Result;
use futures_util::TryStreamExt;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::{COLUMNS, HistoryPage, HistoryQuery, entry_from_row, push_filters};
use crate::{escape_like, helpers::unless_marked};

/// The text a search looks for, `None` for a blank one.
pub(super) fn term(query: &HistoryQuery) -> Option<&str> {
    query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn like(text: &str) -> String {
    format!("%{}%", escape_like(text))
}

fn push_name_matches(builder: &mut QueryBuilder<Sqlite>, query: &HistoryQuery, term: &str) {
    builder
        .push("(name LIKE ")
        .push_bind(like(term))
        .push(" ESCAPE '\\'")
        .push(unless_marked("name", query.search_marked))
        .push(")");
}

/// Adds the condition of the query's search text, when it has one.
///
/// In the shortened form the parts of an address stand as they are stored, and only what stands
/// between them goes: the longest piece of the text is in every address it matches. So for a
/// caller who is answered that form this picks the rows [`short`] then judges.
pub(super) fn push_term(builder: &mut QueryBuilder<Sqlite>, query: &HistoryQuery) {
    let Some(term) = term(query) else {
        return;
    };
    let in_sources = if query.search_whole_addresses {
        term
    } else {
        longest_piece(term)
    };
    builder.push(" AND (");
    push_name_matches(builder, query, term);
    builder
        .push(" OR (sources_json LIKE ")
        .push_bind(like(in_sources))
        .push(" ESCAPE '\\'")
        .push(unless_marked("sources_json", query.search_marked))
        .push("))");
}

/// The longest part of a search text that a shortened address holds in one piece.
fn longest_piece(term: &str) -> &str {
    term.split(['/', '?', '&'])
        .max_by_key(|piece| piece.len())
        .unwrap_or_default()
}

/// [`super::list`] for a caller who is answered shortened addresses: a source counts as a match
/// when its shortened form holds the text. The short form is built from the row, so the rows that
/// may match are read in order and judged here, without holding more than the page.
pub(super) async fn short(
    pool: &SqlitePool,
    query: &HistoryQuery,
    term: &str,
) -> Result<HistoryPage> {
    let mut select: QueryBuilder<Sqlite> = QueryBuilder::new(format!("SELECT {COLUMNS}, "));
    push_name_matches(&mut select, query, term);
    select.push(" AS name_matches FROM download_history");
    push_filters(&mut select, query)?;
    select.push(" ORDER BY finished_at DESC, id DESC");
    let needle = term.to_ascii_lowercase();
    let last = query
        .limit
        .map_or(u64::MAX, |limit| query.offset.saturating_add(limit));
    let mut page = HistoryPage::default();
    let mut rows = select.build().fetch(pool);
    while let Some(row) = rows.try_next().await? {
        let sources: Vec<String> = serde_json::from_str(row.try_get("sources_json")?)?;
        // A name that is a piece of an address is not told, so it is not found either.
        let told = || {
            let name: String = row.try_get("name")?;
            let names = rd_core::AddressNames::of(sources.iter().map(String::as_str));
            anyhow::Ok(names.host_for("", &name).is_none())
        };
        if !(row.try_get::<bool, _>("name_matches")? && told()?) {
            let matches = sources.iter().any(|source| {
                rd_core::shorten_addresses(source, None)
                    .as_deref()
                    .unwrap_or(source)
                    .to_ascii_lowercase()
                    .contains(&needle)
            });
            if !matches {
                continue;
            }
        }
        if (query.offset..last).contains(&page.total) {
            page.entries.push(entry_from_row(&row)?);
        }
        page.total += 1;
    }
    Ok(page)
}
