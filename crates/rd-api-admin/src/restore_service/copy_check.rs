//! The checks of an unpacked copy, shared by the test restore and the restore.

use rd_backup::manifest::PASSWORD_LIST_PART;

use super::*;

/// The checks after the credentials, each on the migrated copy; the updates they collect are
/// written into the copy before the reference checks read it.
pub(super) async fn finish_checks(
    state: &AppState,
    copy: &Path,
    manifest: &rd_backup::Manifest,
    updates: &mut Vec<CopyUpdate>,
    findings: &mut Findings,
    reach: Reach,
) -> Result<(), ApiError> {
    let torrent_members = torrent_members(manifest);
    restore_checks::torrent_sources(state, copy, &torrent_members, updates, findings, reach)
        .await?;
    user_files::settle(&layout(state), copy, manifest, updates, findings).await?;
    restore_copy::apply_updates(copy, updates)
        .await
        .map_err(|error| {
            ApiError::unprocessable("backup.restore_apply_failed", format!("{error:#}"))
        })?;
    restore_checks::references(copy, findings).await?;
    restore_checks::partial_transfers(copy, findings, reach).await?;
    Ok(())
}

/// Removes a work folder when the step that made it did not hand it on.
pub(super) struct WorkFolder(Option<PathBuf>);

impl WorkFolder {
    pub(super) fn keep(mut self) -> PathBuf {
        self.0.take().unwrap_or_default()
    }
}

impl Drop for WorkFolder {
    // Blocking on purpose: a `Drop` cannot await, and it runs only when a check ends early
    // (RD-1110-06).
    fn drop(&mut self) {
        if let Some(folder) = self.0.take()
            && let Err(error) = std::fs::remove_dir_all(&folder)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "a restore work folder could not be removed");
        }
    }
}

/// What a checked copy is, for the restore to stage.
pub(crate) struct Checked {
    pub(crate) report: RestoreReportResponse,
    pub(crate) work: PathBuf,
    pub(crate) minted: Vec<String>,
    pub(crate) manifest: rd_backup::Manifest,
    pub(crate) archive_name: String,
}

/// Unpacks, migrates, remaps and checks a copy. In `Mode::Restore` the credentials go into the
/// secret store and the copy stays for staging; in `Mode::Test` the copy is removed on return.
pub(crate) async fn check(
    state: &AppState,
    audit: &AuditContext,
    request: &RestoreRequest,
    mode: Mode,
) -> Result<Checked, ApiError> {
    let mut minted = Vec::new();
    check_within(
        state,
        audit,
        request,
        mode,
        Reach::Everywhere,
        ReadLimit::default(),
        &mut minted,
    )
    .await
}

/// [`check`] whose unpacking ends at `limit`. `minted` names what went into the secret store, also
/// for a caller that gives up on the check halfway; a finished check takes it along.
pub(crate) async fn check_within(
    state: &AppState,
    audit: &AuditContext,
    request: &RestoreRequest,
    mode: Mode,
    reach: Reach,
    limit: ReadLimit,
    minted: &mut Vec<String>,
) -> Result<Checked, ApiError> {
    let archive = resolve_source(state, &request.source).await?;
    let step = if mode == Mode::Test {
        "test"
    } else {
        "restore"
    };
    let key = open(state, audit, &archive, &request.passphrase, step).await?;
    let layout = layout(state);
    rd_backup::private_folder(&layout.work())
        .await
        .map_err(anyhow::Error::from)?;
    let archive_bytes = tokio::fs::metadata(&archive)
        .await
        .map_err(anyhow::Error::from)?
        .len();
    crate::restore_room::require_room(&layout.work(), archive_bytes).await?;
    let work = WorkFolder(Some(layout.work().join(uuid::Uuid::now_v7().to_string())));
    let folder = work.0.clone().unwrap_or_default();
    let unpack_key = BackupKey::from_stored(key.key_bytes(), &key.salt())?;
    let manifest = inspect::unpack(&archive, unpack_key, &folder, limit)
        .await
        .map_err(api_error)?;
    let copy = folder.join(DATABASE_PART);

    let (schema, counts) = upgraded_copy(&copy, &manifest).await?;

    let mappings: Vec<RequestedMapping> = request
        .mappings
        .iter()
        .map(|mapping| RequestedMapping {
            storage_root_id: mapping.storage_root_id.clone(),
            path: mapping.path.clone(),
        })
        .collect();
    let path_plan = plan::plan_paths(&copy, &mappings)
        .await
        .map_err(api_error)?;
    let session =
        plan::rewrite_session(&folder.join("torrent-session"), &path_plan.mappings, false)
            .await
            .map_err(api_error)?;

    let bundle = checked_bundle(state, &folder, &path_plan.roots, reach).await?;

    let mut findings = Findings::default();
    let plugins = plugins::settle(state, &folder, &manifest, &mut findings).await?;
    let values = crate::backup_credentials::values_of(&folder, &key).await?;
    let mut updates: Vec<CopyUpdate> = path_plan.updates.clone();
    let repeated =
        repeated_hotfolders::leave_out(&copy, &mut updates, &mut findings, reach).await?;
    let outcome = restore_checks::credentials(
        state,
        restore_checks::Credentials {
            copy: &copy,
            bundle: &bundle,
            passphrase: &request.passphrase,
            key: &key,
            mint: mode == Mode::Restore,
            values: &values,
        },
        &mut updates,
        minted,
        &mut findings,
    )
    .await;
    let result = match outcome {
        Ok(()) => finish_checks(state, &copy, &manifest, &mut updates, &mut findings, reach).await,
        Err(error) => Err(error),
    };
    let mut unchecked = PathFindings::default();
    let result = match result {
        Ok(()) => {
            let protected = protected_by(state, &bundle, reach).await;
            protected_paths(&copy, &protected, reach, &mut unchecked, &mut findings).await
        }
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        restore_checks::forget_minted(state, minted).await;
        return Err(error);
    }

    path_findings(&mut findings, &path_plan, &session);
    let roots = roots_report(&path_plan, reach, &mut unchecked, &mut findings).await;
    findings.warn_paths("backup.restore_path_not_checked", &unchecked);

    let report = RestoreReportResponse {
        ok: !findings.has_errors(),
        schema: RestoreSchemaResponse {
            applied: schema.applied,
            known: schema.known,
            migrated: schema.pending,
        },
        counts: RestoreCountsResponse {
            packages: counts.packages,
            downloads: counts.downloads,
            unfinished: counts.unfinished,
            torrents: counts.torrents,
            storage_roots: counts.storage_roots,
            categories: counts.categories,
            accounts: counts.accounts,
            hotfolders: counts.hotfolders.saturating_sub(repeated),
            scripts: manifest.scripts(),
            plugins,
            password_list: manifest.part(PASSWORD_LIST_PART).is_some(),
        },
        roots,
        moved_paths: path_plan.moved + session.moved,
        restored_credentials: findings.restored_credentials,
        problems: findings.into_problems(),
    };
    let archive_name = archive
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if mode == Mode::Test {
        restore_checks::forget_minted(state, minted).await;
        return Ok(Checked {
            report,
            work: PathBuf::new(),
            minted: Vec::new(),
            manifest,
            archive_name,
        });
    }
    Ok(Checked {
        report,
        work: work.keep(),
        minted: std::mem::take(minted),
        manifest,
        archive_name,
    })
}

/// Where a root of the copy lands on this machine: its mapping, or its own path when that is
/// one here; a foreign path nobody mapped lands nowhere.
pub(super) fn lands_on(root: &plan::CopyRoot) -> Option<PathBuf> {
    root.mapped_to
        .clone()
        .or_else(|| root.native.then(|| PathBuf::from(&root.path)))
}

/// How long one folder may take to answer whether it is there.
const FOLDER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Which of `folders` are there, all asked at once. One that does not answer, on a share that is
/// gone, counts as missing instead of holding everything up.
pub(crate) async fn folders_here(folders: impl Iterator<Item = Option<PathBuf>>) -> Vec<bool> {
    let asked: Vec<_> = folders
        .map(|folder| {
            tokio::spawn(async move {
                let Some(folder) = folder else { return false };
                tokio::time::timeout(FOLDER_DEADLINE, tokio::fs::metadata(folder))
                    .await
                    .is_ok_and(|found| found.is_ok_and(|metadata| metadata.is_dir()))
            })
        })
        .collect();
    let mut here = Vec::with_capacity(asked.len());
    for folder in asked {
        here.push(folder.await.unwrap_or(false));
    }
    here
}

pub(super) async fn roots_report(
    path_plan: &plan::PathPlan,
    reach: Reach,
    unchecked: &mut PathFindings,
    findings: &mut Findings,
) -> Vec<RestoreRootPlanResponse> {
    let mut missing = PathFindings::default();
    let mut roots = Vec::with_capacity(path_plan.roots.len());
    let allowed = |path: &PathBuf| reach.allows(&path.to_string_lossy());
    let here = folders_here(
        path_plan
            .roots
            .iter()
            .map(|root| lands_on(root).filter(allowed)),
    )
    .await;
    for (root, exists_here) in path_plan.roots.iter().zip(here) {
        let lands_on = lands_on(root);
        let not_checked = lands_on.as_ref().is_some_and(|path| !allowed(path));
        if let Some(path) = &lands_on
            && !exists_here
        {
            let list = if not_checked {
                &mut *unchecked
            } else {
                &mut missing
            };
            list.add("storage_roots.path", &path.to_string_lossy());
        }
        roots.push(RestoreRootPlanResponse {
            id: root.id.clone(),
            path: root.path.clone(),
            native: root.native,
            mapped_to: root
                .mapped_to
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            exists_here,
            not_checked,
        });
    }
    findings.warn_paths("backup.restore_root_missing", &missing);
    roots
}

/// Checks the copy is a whole SQLite file, reads its schema, refuses one a newer version made,
/// migrates it, refuses schema objects this build would not have created (RD-1190-19) and
/// counts it.
async fn upgraded_copy(
    copy: &Path,
    manifest: &rd_backup::Manifest,
) -> Result<(restore_copy::CopySchema, restore_copy::CopyCounts), ApiError> {
    rd_db::snapshot::check_integrity(copy)
        .await
        .map_err(|error| {
            ApiError::unprocessable("backup.restore_database_damaged", format!("{error:#}"))
        })?;
    let schema = restore_copy::copy_schema(copy)
        .await
        .map_err(|error| ApiError::bad_request("backup.restore_damaged", format!("{error:#}")))?;
    if schema.is_newer() {
        return Err(ApiError::unprocessable(
            "backup.restore_schema_newer",
            "A newer version of rDownloader made this backup; update before restoring it",
        )
        .with_param("version", &manifest.app_version));
    }
    restore_copy::migrate_copy(copy).await.map_err(|error| {
        ApiError::unprocessable("backup.restore_migration_failed", format!("{error:#}"))
    })?;
    let foreign = restore_copy::foreign_schema_objects(copy).await?;
    if !foreign.is_empty() {
        return Err(ApiError::unprocessable(
            "backup.restore_schema_foreign",
            "The backup's database holds tables, indexes, triggers or views this version does \
             not create",
        )
        .with_param("objects", foreign.join(", ")));
    }
    let counts = restore_copy::copy_counts(copy).await?;
    Ok((schema, counts))
}

/// The settings bundle of the copy, once its header and the roots it brings back passed.
async fn checked_bundle(
    state: &AppState,
    folder: &Path,
    roots: &[plan::CopyRoot],
    reach: Reach,
) -> Result<SettingsBundle, ApiError> {
    let bundle: SettingsBundle = serde_json::from_slice(
        &tokio::fs::read(folder.join(SETTINGS_PART))
            .await
            .map_err(anyhow::Error::from)?,
    )
    .map_err(|error| {
        ApiError::unprocessable("backup.restore_settings_unreadable", error.to_string())
    })?;
    crate::settings_backup::validate_header(&bundle)?;
    // Where the copy's roots land here passes the check a root created by hand does, against
    // the scripts and vendor directory the backup brings back as well.
    let protected = protected_by(state, &bundle, reach).await;
    for path in roots.iter().filter_map(lands_on) {
        if reach.allows(&path.to_string_lossy()) {
            crate::protected_roots::refuse_protected(&path, &protected)?;
        }
    }
    Ok(bundle)
}

/// The directories nothing the backup brings may reach, as far as they may be looked at.
async fn protected_by(
    state: &AppState,
    bundle: &SettingsBundle,
    reach: Reach,
) -> Vec<rd_files::ProtectedDirectory> {
    reach.protected(
        crate::protected_roots::protected_directories(state, Some(&bundle.settings)).await,
    )
}

/// The columns whose folders the service writes into or takes files out of: the hot folders and
/// the packages' destinations.
const WRITTEN_FOLDERS: &[restore_copy::CopyColumn] = &[
    written_folder("packages", "destination"),
    written_folder("hotfolders", "path"),
    written_folder("hotfolders", "processed_path"),
    written_folder("hotfolders", "failed_path"),
];

const fn written_folder(table: &'static str, column: &'static str) -> restore_copy::CopyColumn {
    restore_copy::CopyColumn {
        table,
        column,
        key: "rowid",
    }
}

/// Hot folders and package destinations of the remapped copy that reach a protected directory
/// (RD-1190-19): only the storage roots were held to them, so a crafted archive could point a
/// hot folder at the plugin directory or a package at the scripts directory. An error finding:
/// the restore is refused, the test restore says where. Hot folders beyond `reach` go into
/// `unchecked`; a package's destination lies below a storage root, which is named there itself.
async fn protected_paths(
    copy: &Path,
    protected: &[rd_files::ProtectedDirectory],
    reach: Reach,
    unchecked: &mut PathFindings,
    findings: &mut Findings,
) -> Result<(), ApiError> {
    let columns = restore_copy::read_cells(copy, WRITTEN_FOLDERS).await?;
    let mut reached = PathFindings::default();
    for (column, cells) in WRITTEN_FOLDERS.iter().zip(columns) {
        for cell in cells.iter().filter(|cell| native(&cell.value)) {
            let location = || format!("{}.{}", column.table, column.column);
            if !reach.allows(&cell.value) {
                if column.column == "path" {
                    unchecked.add(location(), &cell.value);
                }
            } else if rd_files::protected_collision(Path::new(&cell.value), protected).is_some() {
                reached.add(location(), &cell.value);
            }
        }
    }
    findings.error_paths("backup.restore_path_protected", &reached);
    Ok(())
}

/// The torrent files the backup carries, by their names below the torrent folder.
fn torrent_members(manifest: &rd_backup::Manifest) -> Vec<String> {
    manifest
        .parts
        .iter()
        .filter(|part| part.kind == PartKind::TorrentFile)
        .filter_map(|part| {
            part.name
                .strip_prefix(&format!("{TORRENT_FILES_PREFIX}/"))
                .map(str::to_owned)
        })
        .collect()
}

/// What the path plan and the torrent session found: escapes, foreign paths, missing files.
fn path_findings(
    findings: &mut Findings,
    path_plan: &plan::PathPlan,
    session: &plan::SessionReport,
) {
    findings.error_paths("backup.restore_path_escape", &path_plan.escapes);
    findings.error_paths("backup.restore_path_escape", &session.escapes);
    findings.warn_paths("backup.restore_path_foreign", &path_plan.foreign);
    findings.warn_paths("backup.restore_path_foreign", &session.foreign);
    if !session.missing_files.is_empty() {
        findings.warn(
            "backup.restore_torrent_file_missing",
            session.missing_files.len(),
            session.missing_files.clone(),
        );
    }
}
