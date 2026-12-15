//! The uploaded file, as a multipart form or as base64 in JSON, and the account file in it.
//!
//! The file is the account file itself or a backup: a ZIP of the program's `cfg/` folder, of
//! which only the one entry is unpacked, through the shared ZIP reader of the imports
//! (`rd_api_core::import_upload`), which refuses unsafe names, an oversized entry and a bomb.
//! A folder is chosen in the browser, which sends the account file out of its `cfg/`.

use axum::extract::Multipart;
use rd_api_core::container_upload::{MAX_JSON_CONTAINER_BYTES, decode_base64};
use rd_api_core::import_upload::{ImportFileError, zip_entry};
use zeroize::Zeroizing;

use super::file::{
    ACCOUNT_FILE_NAME, FileRefusal, MAX_ACCOUNT_FILE_BYTES, SourceAccount, read_account_file,
};
use crate::ApiError;

const MIB: usize = 1024 * 1024;

/// The largest backup read: what an upload route carries, less its framing.
pub const MAX_BACKUP_BYTES: usize = 64 * MIB;

/// What a request carried.
pub(super) struct Uploaded {
    pub bytes: Zeroizing<Vec<u8>>,
    pub file_name: Option<String>,
    /// The import's selection; `None` in a preview, and in an import that forgot it.
    pub entries: Option<Vec<u32>>,
    pub check: bool,
}

impl Uploaded {
    pub(super) fn from_json(
        content: &str,
        file_name: Option<String>,
        entries: Option<Vec<u32>>,
        check: bool,
    ) -> Result<Self, ApiError> {
        Ok(Self {
            bytes: Zeroizing::new(decode_base64(content, MAX_JSON_CONTAINER_BYTES)?),
            file_name,
            entries,
            check,
        })
    }

    /// Reads a multipart form: `file`, and for the import `entries` (a JSON list of numbers)
    /// and `check` (`true`).
    pub(super) async fn from_multipart(mut multipart: Multipart) -> Result<Self, ApiError> {
        let invalid = |error: axum::extract::multipart::MultipartError| {
            ApiError::bad_request("request.multipart_invalid", error.to_string())
        };
        let mut file = None;
        let mut entries = None;
        let mut check = false;
        while let Some(field) = multipart.next_field().await.map_err(invalid)? {
            match field.name() {
                Some("file") => {
                    let name = field.file_name().map(str::to_owned);
                    let bytes = field.bytes().await.map_err(invalid)?;
                    file = Some((Zeroizing::new(bytes.to_vec()), name));
                }
                Some("entries") => {
                    let text = field.text().await.map_err(invalid)?;
                    entries = Some(serde_json::from_str::<Vec<u32>>(&text).map_err(|_| {
                        ApiError::bad_request(
                            "account_import.entries_invalid",
                            "The selection is not a list of entry numbers",
                        )
                    })?);
                }
                Some("check") => check = field.text().await.map_err(invalid)?.trim() == "true",
                _ => {}
            }
        }
        let (bytes, file_name) = file.ok_or_else(|| {
            ApiError::bad_request(
                "request.multipart_missing_file",
                "Multipart field 'file' is missing",
            )
        })?;
        Ok(Self {
            bytes,
            file_name,
            entries,
            check,
        })
    }

    /// The accounts of the uploaded file.
    pub(super) fn accounts(&self) -> Result<Vec<SourceAccount>, ApiError> {
        let account_file = account_file(&self.bytes, self.file_name.as_deref())?;
        read_account_file(&account_file).map_err(file_refusal)
    }
}

/// The account file itself, or the one entry of a backup that is it.
fn account_file(bytes: &[u8], file_name: Option<&str>) -> Result<Zeroizing<Vec<u8>>, ApiError> {
    if !is_backup(bytes, file_name) {
        if bytes.len() > MAX_ACCOUNT_FILE_BYTES {
            return Err(file_refusal(FileRefusal::TooLarge));
        }
        return Ok(Zeroizing::new(bytes.to_vec()));
    }
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(too_large(MAX_BACKUP_BYTES));
    }
    zip_entry(bytes, &is_account_entry, MAX_ACCOUNT_FILE_BYTES as u64)
        .map(Zeroizing::new)
        .map_err(zip_refusal)
}

/// A ZIP by its first bytes, or by a backup's name.
fn is_backup(bytes: &[u8], file_name: Option<&str>) -> bool {
    let named = file_name.is_some_and(|name| {
        let name = name.trim().to_ascii_lowercase();
        name.ends_with(".jd2backup") || name.ends_with(".zip")
    });
    named || bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

/// The entry that is the account file, wherever in the backup it sits.
fn is_account_entry(name: &str) -> bool {
    name.rsplit(['/', '\\']).next() == Some(ACCOUNT_FILE_NAME)
}

pub(super) fn file_refusal(refusal: FileRefusal) -> ApiError {
    if refusal == FileRefusal::TooLarge {
        return too_large(MAX_ACCOUNT_FILE_BYTES);
    }
    ApiError::bad_request(refusal.code(), refusal.message())
}

fn too_large(max_bytes: usize) -> ApiError {
    let max_mib = max_bytes / MIB;
    ApiError::payload_too_large(
        FileRefusal::TooLarge.code(),
        format!("The file exceeds the {max_mib} MiB an account import reads"),
    )
    .with_param("max_mib", max_mib)
}

/// The shared ZIP reader's refusal, under its own code. Never names the entry it met.
fn zip_refusal(error: ImportFileError) -> ApiError {
    let code = error.code();
    if matches!(error, ImportFileError::TooLarge) {
        return ApiError::payload_too_large(code, "The account file in the backup is too large");
    }
    ApiError::bad_request(code, "The backup does not hold a readable account file")
}

#[cfg(test)]
mod tests {
    use super::{is_account_entry, is_backup};

    #[test]
    fn the_account_file_is_found_anywhere_in_a_backup_and_nothing_else_is() {
        let name = super::ACCOUNT_FILE_NAME;
        assert!(is_account_entry(&format!("cfg/{name}")));
        assert!(is_account_entry(name));
        assert!(is_account_entry(&format!("backup\\cfg\\{name}")));
        assert!(!is_account_entry(&format!("cfg/{name}.backup")));
        assert!(!is_account_entry(
            "cfg/org.jdownloader.settings.GeneralSettings.json"
        ));
    }

    #[test]
    fn a_backup_is_known_by_its_bytes_or_its_name() {
        assert!(is_backup(b"PK\x03\x04rest", None));
        assert!(is_backup(b"anything", Some("Settings.JD2BACKUP")));
        assert!(!is_backup(&[0_u8; 32], Some("accounts.ejs")));
    }
}
