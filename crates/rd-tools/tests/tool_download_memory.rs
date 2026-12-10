//! A tool download goes to a staging file, never into memory whole (RD-1560-25).
//!
//! A binary of its own, with one case: it reads the process's peak memory, which any other case
//! running beside it would add to. The 200 MiB archive is written to disk and served from there
//! in 64 KiB pieces, so the test itself holds no more than one of them at a time.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use axum::{Router, body::Body, routing::get};
use rd_core::{ManagedToolSettings, SignedDuration, Timestamp};
use rd_tools::{
    ArchiveFormat, ManagedToolService, TOOL_MANIFEST_SCHEMA_VERSION, ToolEntry, ToolManifest,
    download::{DOWNLOAD_FILE_NAME, executable_name},
};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

const MIB: u64 = 1024 * 1024;
const ARCHIVE_BYTES: u64 = 200 * MIB;
const PIECE: usize = 64 * 1024;

/// A stored (uncompressed) ZIP of about 200 MiB holding the tool, written piece by piece.
fn write_archive(path: &Path) {
    let mut writer = zip::ZipWriter::new(std::fs::File::create(path).expect("archive"));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer
        .start_file(executable_name("yt-dlp"), options)
        .expect("member");
    let piece: Vec<u8> = (0..PIECE).map(|index| (index % 251) as u8).collect();
    for _ in 0..ARCHIVE_BYTES / PIECE as u64 {
        writer.write_all(&piece).expect("write member");
    }
    writer.finish().expect("finish the archive");
}

/// The archive's size and SHA-256, read in pieces.
fn measure(path: &Path) -> (u64, String) {
    let mut file = std::fs::File::open(path).expect("open archive");
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; PIECE];
    let mut size = 0_u64;
    loop {
        let read = file.read(&mut buffer).expect("read archive");
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    (size, hex::encode(hasher.finalize()))
}

/// Whether some staging directory of `tool_directory` holds a download with bytes in it.
fn staging_file_exists(tool_directory: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(tool_directory) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_name().to_string_lossy().starts_with(".install-")
            && std::fs::metadata(entry.path().join(DOWNLOAD_FILE_NAME))
                .is_ok_and(|metadata| metadata.len() > 0)
    })
}

/// Serves `archive` in pieces; half way through it looks for the staging file.
fn release_server(archive: PathBuf, tool_directory: PathBuf, seen: Arc<AtomicBool>) -> Router {
    Router::new().route(
        "/yt-dlp.zip",
        get(move || {
            let (archive, tool_directory, seen) =
                (archive.clone(), tool_directory.clone(), Arc::clone(&seen));
            async move {
                let file = tokio::fs::File::open(&archive).await.expect("archive");
                let sent = Arc::new(AtomicU64::new(0));
                let stream = futures_util::stream::unfold(Some(file), move |file| {
                    let (tool_directory, seen, sent) =
                        (tool_directory.clone(), Arc::clone(&seen), Arc::clone(&sent));
                    async move {
                        let mut file = file?;
                        let mut piece = vec![0_u8; PIECE];
                        let read = file.read(&mut piece).await.ok().filter(|read| *read > 0)?;
                        piece.truncate(read);
                        let total = sent.fetch_add(read as u64, Ordering::Relaxed) + read as u64;
                        if total >= ARCHIVE_BYTES / 2
                            && !seen.load(Ordering::Relaxed)
                            && staging_file_exists(&tool_directory)
                        {
                            seen.store(true, Ordering::Relaxed);
                        }
                        Some((
                            Ok::<_, std::io::Error>(axum::body::Bytes::from(piece)),
                            Some(file),
                        ))
                    }
                });
                Body::from_stream(stream)
            }
        }),
    )
}

/// The process's peak resident memory in KiB, reset first where Linux allows it.
#[cfg(target_os = "linux")]
fn reset_and_read_peak(reset: bool) -> u64 {
    if reset {
        // `5` resets the peak to what is resident now (proc(5), `clear_refs`).
        let _ = std::fs::write("/proc/self/clear_refs", "5");
    }
    let status = std::fs::read_to_string("/proc/self/status").expect("status");
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .expect("VmHWM")
}

#[tokio::test]
async fn a_200_mib_archive_is_installed_from_a_staging_file_not_from_memory() {
    let directory = tempfile::tempdir().expect("tempdir");
    let archive = directory.path().join("yt-dlp.zip");
    write_archive(&archive);
    let (size, sha256) = measure(&archive);
    assert!(size > ARCHIVE_BYTES, "{size}");

    let store = rd_tools::store_root(&directory.path().join("data"));
    let seen = Arc::new(AtomicBool::new(false));
    let server = rd_testkit::serve(release_server(
        archive,
        store.join("yt-dlp"),
        Arc::clone(&seen),
    ))
    .await;
    let database = rd_db::Database::open(directory.path().join("tools.sqlite3"))
        .await
        .expect("database");
    let service = ManagedToolService::new(
        database,
        store.clone(),
        ManagedToolSettings {
            managed_tools_enabled: true,
            managed_tools_manifest_url: None,
            tool_compatibility_overrides: Vec::new(),
        },
    );
    service.load().await;
    service.adopt_unverified_manifest(ToolManifest {
        schema_version: TOOL_MANIFEST_SCHEMA_VERSION,
        sequence: 2,
        issued_at: Timestamp::now(),
        not_after: Some(Timestamp::now() + SignedDuration::from_hours(24)),
        tools: vec![ToolEntry {
            name: "yt-dlp".to_owned(),
            version: "2026.12.01".to_owned(),
            platform: rd_tools::platform::current().to_owned(),
            url: format!("http://{}/yt-dlp.zip", server.addr()),
            sha256,
            size,
            archive: ArchiveFormat::Zip,
            members: vec![executable_name("yt-dlp")],
            min_app_version: None,
            max_app_version: None,
        }],
        compatibility: Vec::new(),
    });

    #[cfg(target_os = "linux")]
    let before = reset_and_read_peak(true);
    let installed = service.install("yt-dlp", None).await.expect("install");
    #[cfg(target_os = "linux")]
    {
        let grown = reset_and_read_peak(false).saturating_sub(before);
        assert!(
            grown < 32 * 1024,
            "the install grew the peak memory by {grown} KiB: the archive was held in memory"
        );
    }

    assert_eq!(installed, "2026.12.01");
    assert!(
        seen.load(Ordering::Relaxed),
        "half way through, the download was not in a staging file"
    );
    let version = store.join("yt-dlp").join("2026.12.01");
    let tool = std::fs::metadata(version.join(executable_name("yt-dlp"))).expect("the tool");
    assert_eq!(tool.len(), ARCHIVE_BYTES);
    assert!(
        !version.join(DOWNLOAD_FILE_NAME).exists(),
        "the download is not part of the version"
    );
}
