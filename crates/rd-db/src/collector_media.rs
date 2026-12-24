//! Media-specific LinkGrabber operations: playlist fan-out and variant selection; and the name a
//! queued media download writes to.

use anyhow::{Context, Result, bail};
use rd_core::{
    CandidateId, DownloadId, DownloadState, EventEnvelope, EventKind, LinkCandidate,
    MediaCandidate, MediaCandidateState, MediaInfo, MediaSelectionUpdate, Timestamp,
};
use sqlx::{Connection, QueryBuilder, Sqlite, SqliteConnection};

use crate::{
    Database,
    collector_store::{CandidateRow, GET_CANDIDATE, insert_event},
    commands::DownloadsCommand,
    enum_string,
    error::{StoreError, StoreErrorKind},
    writer,
};

/// Appends one candidate per probed playlist entry beside the link `playlist` (skips URLs its
/// package already knows), put there by whom the link was and held to its address rule (RD-1660-04).
pub(crate) async fn add_media_candidates(
    connection: &mut SqliteConnection,
    playlist: CandidateId,
    entries: Vec<MediaCandidate>,
) -> Result<(Vec<LinkCandidate>, EventEnvelope)> {
    type Beside = (String, String, Option<String>, Option<String>);
    let (package_id, batch_id, category_id, set_by): Beside = sqlx::query_as(
        "SELECT p.id, p.batch_id, p.category_id, c.package_set_by FROM link_candidates c \
             JOIN collector_packages p ON p.id = c.package_id WHERE c.id = ?",
    )
    .bind(playlist.to_string())
    .fetch_optional(&mut *connection)
    .await?
    .context(StoreError::not_found("collector package not found"))?;
    let mut tx = connection.begin().await?;
    let mut position: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) FROM link_candidates WHERE package_id = ?",
    )
    .bind(&package_id)
    .fetch_one(&mut *tx)
    .await?;
    let mut ids = Vec::with_capacity(entries.len());
    for MediaCandidate { info, state } in entries {
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM link_candidates WHERE url = ? AND package_id = ?)",
        )
        .bind(info.page_url.as_str())
        .bind(&package_id)
        .fetch_one(&mut *tx)
        .await?;
        if exists != 0 {
            continue;
        }
        position += 1;
        let id = CandidateId::new();
        let file_name = media_file_name(&info);
        let size = info
            .selected_variant()
            .and_then(|variant| variant.filesize_approx)
            .and_then(|value| i64::try_from(value).ok());
        sqlx::query(
            "INSERT INTO link_candidates (id, batch_id, url, state, file_name, size, provider, category_id, priority, package_id, position, checked_at, media_json, media_formats_json, created_at, package_set_by, remote_reach) \
             VALUES (?, ?, ?, 'online', ?, ?, ?, ?, 0, ?, ?, ?, ?, ?, ?, ?, (SELECT remote_reach FROM link_candidates WHERE id = ?))",
        )
        .bind(id.to_string())
        .bind(&batch_id)
        .bind(info.page_url.as_str())
        .bind(&file_name)
        .bind(size)
        .bind(rd_core::MEDIA_PROVIDER)
        .bind(&category_id)
        .bind(&package_id)
        .bind(position)
        .bind(Timestamp::now())
        .bind(serde_json::to_string(&info)?)
        .bind(serde_json::to_string(&state)?)
        .bind(Timestamp::now())
        .bind(&set_by)
        .bind(playlist.to_string())
        .execute(&mut *tx)
        .await?;
        ids.push(id);
    }
    let event = EventEnvelope::new(
        EventKind::CollectorChanged,
        serde_json::json!({ "package_id": package_id, "added_candidates": ids.len() }),
    );
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    let mut created = Vec::with_capacity(ids.len());
    for id in ids {
        let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
            .bind(id.to_string())
            .fetch_one(&mut *connection)
            .await?
            .try_into()?;
        created.push(candidate);
    }
    Ok((created, event))
}

/// Switches the selected variant of a media candidate (also updates the file name/size).
pub(crate) async fn set_media_variant(
    connection: &mut SqliteConnection,
    id: CandidateId,
    variant_id: &str,
) -> Result<(LinkCandidate, EventEnvelope)> {
    let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
        .bind(id.to_string())
        .fetch_optional(&mut *connection)
        .await?
        .context(StoreError::not_found("link candidate not found"))?
        .try_into()?;
    let Some(mut info) = candidate.media.clone() else {
        bail!(StoreError::new(
            StoreErrorKind::NoMediaMetadata,
            "link candidate has no media metadata"
        ));
    };
    if !info.variants.iter().any(|variant| variant.id == variant_id) {
        bail!(StoreError::new(
            StoreErrorKind::UnknownMediaVariant,
            "unknown media variant"
        ));
    }
    info.selected = variant_id.to_owned();
    let file_name = media_file_name(&info);
    let size = info
        .selected_variant()
        .and_then(|variant| variant.filesize_approx)
        .and_then(|value| i64::try_from(value).ok());
    let mut tx = connection.begin().await?;
    let result = sqlx::query(
        "UPDATE link_candidates SET media_json = ?, file_name = ?, size = ? \
         WHERE id = ? AND state NOT IN ('resolving', 'enqueued')",
    )
    .bind(serde_json::to_string(&info)?)
    .bind(&file_name)
    .bind(size)
    .bind(id.to_string())
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        bail!(StoreError::busy("link candidate is busy"));
    }
    let event = EventEnvelope::new(
        EventKind::CollectorChanged,
        serde_json::json!({ "candidate_id": id, "variant": variant_id }),
    );
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
        .bind(id.to_string())
        .fetch_one(&mut *connection)
        .await?
        .try_into()?;
    let _ = enum_string(candidate.state)?;
    Ok((candidate, event))
}

/// Re-routes a candidate to another provider after the online check learned what it is
/// (RD-080-06).
///
/// A live manifest cannot be told apart from a recorded one by its address, only by its
/// body, so the provider assigned at intake is a guess the check is allowed to correct.
pub(crate) async fn set_provider(
    connection: &mut SqliteConnection,
    id: CandidateId,
    provider: &str,
) -> Result<(LinkCandidate, EventEnvelope)> {
    let mut tx = connection.begin().await?;
    let result = sqlx::query(
        "UPDATE link_candidates SET provider = ? \
         WHERE id = ? AND state NOT IN ('enqueued')",
    )
    .bind(provider)
    .bind(id.to_string())
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        bail!(StoreError::busy(
            "link candidate is already queued or does not exist"
        ));
    }
    let event = EventEnvelope::new(
        EventKind::CollectorChanged,
        serde_json::json!({ "candidate_id": id, "provider": provider }),
    );
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
        .bind(id.to_string())
        .fetch_one(&mut *connection)
        .await?
        .try_into()?;
    Ok((candidate, event))
}

/// Sets the cookie/authentication profile a candidate is queued with (RD-080-04).
///
/// The selection is stored as the same two columns `downloads` uses, so the value survives
/// the hand-off to the queue unchanged rather than being re-derived there.
pub(crate) async fn set_auth_profile(
    connection: &mut SqliteConnection,
    id: CandidateId,
    selection: rd_core::AuthProfileSelection,
) -> Result<(LinkCandidate, EventEnvelope)> {
    let (profile_id, pinned) = selection.to_columns();
    let mut tx = connection.begin().await?;
    let result = sqlx::query(
        "UPDATE link_candidates SET auth_profile_id = ?, auth_profile_pinned = ? \
         WHERE id = ? AND state NOT IN ('resolving', 'enqueued')",
    )
    .bind(profile_id.map(|value| value.to_string()))
    .bind(i64::from(pinned))
    .bind(id.to_string())
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        bail!(StoreError::busy("link candidate is busy or does not exist"));
    }
    // The profile id is deliberately not in the payload: an event fans out to every
    // connected client, and which session a link uses is nobody else's business.
    let event = EventEnvelope::new(
        EventKind::CollectorChanged,
        serde_json::json!({ "candidate_id": id }),
    );
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
        .bind(id.to_string())
        .fetch_one(&mut *connection)
        .await?
        .try_into()?;
    Ok((candidate, event))
}

/// The format inventory and criteria stored beside a media candidate.
///
/// Returns `None` for a candidate probed before RD-080-01 or for one that is not a media
/// link; the caller then falls back to the bounded variant list on the candidate itself.
pub(crate) async fn candidate_media_state(
    connection: &mut SqliteConnection,
    id: CandidateId,
) -> Result<Option<MediaCandidateState>> {
    let stored: Option<Option<String>> =
        sqlx::query_scalar("SELECT media_formats_json FROM link_candidates WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&mut *connection)
            .await?;
    stored
        .flatten()
        .map(|json| serde_json::from_str(&json).context("stored media format inventory"))
        .transpose()
}

/// Stores the probed format inventory beside a media candidate.
///
/// Separate from the link-check result on purpose: the result carries the bounded variant
/// list that every client sees, while the inventory can hold up to
/// [`rd_core::MAX_MEDIA_FORMATS`] entries and is only ever fetched for the one candidate
/// whose selector is open.
pub(crate) async fn set_media_inventory(
    connection: &mut SqliteConnection,
    id: CandidateId,
    state: MediaCandidateState,
) -> Result<()> {
    sqlx::query("UPDATE link_candidates SET media_formats_json = ? WHERE id = ?")
        .bind(serde_json::to_string(&state)?)
        .bind(id.to_string())
        .execute(&mut *connection)
        .await?;
    Ok(())
}

/// Stores a resolved format selection on a media candidate.
///
/// The chosen variant replaces any previous entry with the same id and becomes the selected
/// one, so the bounded variant list a client already holds keeps describing what will be
/// downloaded. The criteria are stored alongside the inventory, which is what makes the
/// choice survive a re-probe.
pub(crate) async fn set_media_selection(
    connection: &mut SqliteConnection,
    id: CandidateId,
    update: MediaSelectionUpdate,
) -> Result<(LinkCandidate, EventEnvelope)> {
    let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
        .bind(id.to_string())
        .fetch_optional(&mut *connection)
        .await?
        .context(StoreError::not_found("link candidate not found"))?
        .try_into()?;
    let Some(mut info) = candidate.media.clone() else {
        bail!(StoreError::new(
            StoreErrorKind::NoMediaMetadata,
            "link candidate has no media metadata"
        ));
    };
    let MediaSelectionUpdate { criteria, variant } = update;
    info.variants.retain(|existing| existing.id != variant.id);
    info.selected.clone_from(&variant.id);
    info.variants.push(variant);
    let mut state = candidate_media_state(&mut *connection, id)
        .await?
        .unwrap_or_default();
    state.criteria = criteria;
    let file_name = media_file_name(&info);
    let size = info
        .selected_variant()
        .and_then(|variant| variant.filesize_approx)
        .and_then(|value| i64::try_from(value).ok());
    let mut tx = connection.begin().await?;
    let result = sqlx::query(
        "UPDATE link_candidates SET media_json = ?, media_formats_json = ?, file_name = ?, size = ? \
         WHERE id = ? AND state NOT IN ('resolving', 'enqueued')",
    )
    .bind(serde_json::to_string(&info)?)
    .bind(serde_json::to_string(&state)?)
    .bind(&file_name)
    .bind(size)
    .bind(id.to_string())
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        bail!(StoreError::busy("link candidate is busy"));
    }
    let event = EventEnvelope::new(
        EventKind::CollectorChanged,
        serde_json::json!({ "candidate_id": id, "variant": info.selected }),
    );
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    let candidate: LinkCandidate = sqlx::query_as::<_, CandidateRow>(GET_CANDIDATE)
        .bind(id.to_string())
        .fetch_one(&mut *connection)
        .await?
        .try_into()?;
    let _ = enum_string(candidate.state)?;
    Ok((candidate, event))
}

/// What [`claim_output`] did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OutputClaim {
    /// The path is this download's; `false` when another unfinished one holds it.
    pub(crate) held: bool,
    /// The row was given another file name.
    pub(crate) renamed: bool,
}

/// A name an unfinished media download holds, see [`Database::unfinished_media_outputs`].
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct UnfinishedMediaOutput {
    pub download_id: String,
    pub package_id: String,
    /// The folder of its package.
    pub destination: String,
    /// The claimed path below that folder, without an extension.
    pub output: String,
}

/// Records that media download `id` alone writes to `output`, its path below the package folder
/// without an extension, and names the row `file_name` (RD-1620-12).
///
/// The claim is a key of its own in `media_json`, beside the selection: only the runner asks for
/// it, and no reader of the selection sees it. It lasts until the row goes, so a reset download
/// comes back to its name; from a finished one another download may take it, because what is on
/// disk speaks for that one. The writer runs one command at a time, which makes two downloads
/// asking at once take turns.
pub(crate) async fn claim_output(
    connection: &mut SqliteConnection,
    id: DownloadId,
    output: &str,
    file_name: &str,
) -> Result<OutputClaim> {
    let id = id.to_string();
    let mut tx = connection.begin().await?;
    let (destination, previous): (String, String) = sqlx::query_as(
        "SELECT packages.destination, downloads.file_name FROM downloads \
         JOIN packages ON packages.id = downloads.package_id WHERE downloads.id = ?",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?
    .context(StoreError::not_found("download not found"))?;
    let others: Vec<(String, String)> = sqlx::query_as(
        "SELECT downloads.id, downloads.state FROM downloads \
         JOIN packages ON packages.id = downloads.package_id \
         WHERE packages.destination = ? AND downloads.id <> ? AND downloads.kind = 'media' \
         AND CASE WHEN json_valid(downloads.media_json) \
             THEN json_extract(downloads.media_json, '$.claimed_output') END = ? COLLATE NOCASE",
    )
    .bind(&destination)
    .bind(&id)
    .bind(output)
    .fetch_all(&mut *tx)
    .await?;
    if others.iter().any(|(_, state)| state != "completed") {
        return Ok(OutputClaim {
            held: false,
            renamed: false,
        });
    }
    for (other, _) in &others {
        sqlx::query(
            "UPDATE downloads SET media_json = json_remove(media_json, '$.claimed_output') \
             WHERE id = ?",
        )
        .bind(other)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE downloads SET media_json = json_set(media_json, '$.claimed_output', ?), \
         file_name = ?, updated_at = ? WHERE id = ?",
    )
    .bind(output)
    .bind(file_name)
    .bind(Timestamp::now())
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(OutputClaim {
        held: true,
        renamed: previous != file_name,
    })
}

/// The statement of [`Database::unfinished_media_outputs`] behind `prefix`, which is empty but in
/// the test that asks for its plan. It names the open states: `<> 'completed'` reads every row.
pub(crate) fn unfinished_outputs_query(prefix: &str) -> QueryBuilder<Sqlite> {
    let mut query = QueryBuilder::new(prefix);
    query.push(
        "SELECT * FROM (SELECT downloads.id AS download_id, \
         packages.id AS package_id, packages.destination AS destination, \
         CASE WHEN json_valid(downloads.media_json) \
         THEN json_extract(downloads.media_json, '$.claimed_output') END AS output \
         FROM downloads JOIN packages ON packages.id = downloads.package_id \
         WHERE downloads.kind = 'media' AND downloads.state IN (",
    );
    let mut open = query.separated(", ");
    for state in DownloadState::ALL {
        if state != DownloadState::Completed {
            open.push_bind(state.to_string());
        }
    }
    query.push(")) WHERE output IS NOT NULL");
    query
}

impl Database {
    /// Claims `output` for media download `id` and names the row `file_name`; `false`, with
    /// nothing changed, while another unfinished download of the same folder holds it.
    pub async fn claim_media_output(
        &self,
        id: DownloadId,
        output: String,
        file_name: String,
    ) -> Result<bool> {
        writer::request(&self.writer, |reply| DownloadsCommand::ClaimMediaOutput {
            id,
            output,
            file_name,
            reply,
        })
        .await
    }

    /// Every claim of a media download that is not finished (RD-1630-04).
    pub async fn unfinished_media_outputs(&self) -> Result<Vec<UnfinishedMediaOutput>> {
        Ok(unfinished_outputs_query("")
            .build_query_as()
            .fetch_all(&self.readers)
            .await?)
    }

    /// What [`Self::claim_media_output`] recorded for `id`; `None` before its first run.
    pub async fn claimed_media_output(&self, id: DownloadId) -> Result<Option<String>> {
        let claimed: Option<Option<String>> = sqlx::query_scalar(
            "SELECT CASE WHEN json_valid(media_json) \
             THEN json_extract(media_json, '$.claimed_output') END FROM downloads WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.readers)
        .await?;
        Ok(claimed.flatten())
    }
}

/// `<sanitised title>.<ext of the selected variant>`.
pub fn media_file_name(info: &MediaInfo) -> String {
    let ext = info
        .selected_variant()
        .map(|variant| variant.ext.clone())
        .unwrap_or_else(|| "mp4".to_owned());
    let stem = rd_files::sanitize_file_name(info.title.trim());
    format!("{stem}.{ext}")
}
