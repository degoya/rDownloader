//! The default priority of a category's new packages (RD-1590-04). See
//! `migrations/0154_category_default_priority.sql`.
//!
//! One statement and its `category.changed` event in one transaction, like the category's download
//! window: there is no state between two writes for a crash to leave.

use anyhow::Result;
use rd_core::{CategoryId, DownloadPriority, EventEnvelope, EventKind, Timestamp};
use sqlx::{Connection, SqliteConnection};

use crate::{Database, commands::ConfigCommand, writer};

impl Database {
    /// Sets the priority a new package of the category gets when it brings none of its own, or
    /// removes it with `None`; `false` when there is no such category.
    pub async fn set_category_default_priority(
        &self,
        id: CategoryId,
        priority: Option<DownloadPriority>,
    ) -> Result<bool> {
        writer::request(&self.writer, |reply| {
            ConfigCommand::SetCategoryDefaultPriority {
                id,
                priority,
                reply,
            }
        })
        .await
    }
}

/// The priority a new package is written with and whether it was chosen: the one somebody
/// chose, or, without a choice, its category's default and `normal` without one (RD-1590-04,
/// RD-1590-06). A chosen `normal` stays `normal` in a category whose default is `high`.
///
/// Read inside the insert's own transaction or connection, so the package and the category it
/// read are one state.
pub(crate) async fn effective_priority(
    connection: &mut SqliteConnection,
    category_id: Option<&str>,
    chosen: Option<DownloadPriority>,
) -> Result<(DownloadPriority, bool)> {
    if let Some(chosen) = chosen {
        return Ok((chosen, true));
    }
    Ok((inherited_priority(connection, category_id).await?, false))
}

/// The category's default priority, `normal` without a category or a default.
pub(crate) async fn inherited_priority(
    connection: &mut SqliteConnection,
    category_id: Option<&str>,
) -> Result<DownloadPriority> {
    let Some(category_id) = category_id else {
        return Ok(DownloadPriority::Normal);
    };
    let inherited: Option<Option<i64>> =
        sqlx::query_scalar("SELECT default_priority FROM categories WHERE id = ?")
            .bind(category_id)
            .fetch_optional(&mut *connection)
            .await?;
    Ok(inherited
        .flatten()
        .and_then(|value| i32::try_from(value).ok())
        .map_or(DownloadPriority::Normal, DownloadPriority::from_i32))
}

/// The writer half: one update and its `category.changed` event.
pub(crate) async fn set_category_default_priority(
    connection: &mut SqliteConnection,
    id: CategoryId,
    priority: Option<DownloadPriority>,
) -> Result<(bool, EventEnvelope)> {
    let mut transaction = connection.begin().await?;
    let changed =
        sqlx::query("UPDATE categories SET default_priority = ?, updated_at = ? WHERE id = ?")
            .bind(priority.map(DownloadPriority::as_i32))
            .bind(Timestamp::now())
            .bind(id.to_string())
            .execute(&mut *transaction)
            .await?
            .rows_affected()
            > 0;
    let event = EventEnvelope::new(
        EventKind::CategoryChanged,
        serde_json::json!({ "resource": "category", "id": id }),
    );
    writer::insert_event(&mut transaction, &event).await?;
    transaction.commit().await?;
    Ok((changed, event))
}

#[cfg(test)]
#[path = "category_priority_store_tests.rs"]
mod tests;
