//! What a post-processing step is named after.

use anyhow::Result;
use rd_core::PostprocessKind;

use crate::enum_string;

/// What a step is named after and found by. An upload's target can carry connection parameters
/// that are for the tool alone (RD-1630-04), so its step goes by the target as it may be shown:
/// in the row, in the event and to whoever looks for the step. The settings keep the target
/// itself, and every run takes it from there.
pub(crate) fn shown_source(kind: PostprocessKind, source: String) -> String {
    if kind == PostprocessKind::Upload {
        rd_core::redact_remote(&source)
    } else {
        source
    }
}

/// [`shown_source`] for a step being planned. One an earlier version recorded under the target
/// as it was entered is taken over under the shown name.
pub(crate) async fn planned_source(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner_id: &str,
    kind: PostprocessKind,
    source: String,
) -> Result<String> {
    let shown = shown_source(kind, source.clone());
    if shown != source {
        sqlx::query(
            "UPDATE OR REPLACE postprocess_steps SET source_path = ? \
             WHERE owner_id = ? AND kind = ? AND source_path = ?",
        )
        .bind(&shown)
        .bind(owner_id)
        .bind(enum_string(kind)?)
        .bind(source)
        .execute(&mut **tx)
        .await?;
    }
    Ok(shown)
}
