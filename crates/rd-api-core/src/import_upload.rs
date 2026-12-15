//! A configuration file of another program, handed in for an import (RD-1590-01, RD-1590-02,
//! RD-1590-04).
//!
//! The imports of accounts, Usenet servers and categories each read a file the person chose on
//! their own machine: an `.ini`, a `.conf`, an export or a backup archive. This module is what they
//! share in front of their own readers:
//!
//! * the body: a multipart upload or a JSON document with the file as base64, on the same route,
//!   read into an [`ImportFile`] whose bytes are zeroed when it is dropped — such a file carries
//!   passwords, and nothing of it is kept between the preview and the takeover;
//! * the size limits, [`MAX_TEXT_BYTES`] for a text file and [`MAX_ARCHIVE_BYTES`] for an archive;
//! * [`zip_entry`], which takes exactly ONE named member out of a ZIP archive and refuses the
//!   archive instead of guessing: a member name that climbs out (`..`) or is absolute, a member
//!   that inflates past its limit or past [`MAX_RATIO`] times its compressed size, an archive that
//!   lists more than [`MAX_ENTRIES`] members.
//!
//! Every refusal is an [`ImportFileError`] with a stable code under `import.`.

use std::io::{Cursor, Read};

use axum::extract::Multipart;
use secrecy::zeroize::{Zeroize, Zeroizing};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::{ApiError, container_upload::JsonOrMultipart};

const MIB: usize = 1024 * 1024;

/// The largest text file an import reads: an `.ini` or a `.conf` is a few kilobytes.
pub const MAX_TEXT_BYTES: usize = MIB;

/// The largest archive an import reads, of which only one member is ever inflated.
pub const MAX_ARCHIVE_BYTES: usize = 16 * MIB;

/// The most members an archive may list before it is refused as a bomb.
pub const MAX_ENTRIES: usize = 1024;

/// How many times its compressed size a member may inflate to. Text compresses to a tenth or so;
/// a decompression bomb to a thousandth.
pub const MAX_RATIO: u64 = 100;

/// Below this size a member is not held to [`MAX_RATIO`]: a short run of equal bytes compresses
/// far better than text and is no threat.
const RATIO_FLOOR: u64 = 64 * 1024;

/// The body limit of an import route: the base64 of the largest archive and a little framing.
pub const IMPORT_BODY_LIMIT_BYTES: usize = MAX_ARCHIVE_BYTES.div_ceil(3) * 4 + MIB;

const _: () = assert!(IMPORT_BODY_LIMIT_BYTES < crate::container_upload::BODY_LIMIT_BYTES);

/// Why a handed-in file is not read, with a stable code each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportFileError {
    /// The file, or the member taken out of an archive, is over its limit.
    TooLarge,
    /// An archive was expected (or announced by its signature) and this is none that can be read:
    /// damaged, encrypted, or no ZIP at all.
    NotZip,
    /// The archive holds no member the import reads.
    EntryMissing,
    /// A member's name is absolute or climbs out of the archive (`..`).
    UnsafeName,
    /// The archive inflates past what it declares or past [`MAX_RATIO`], or lists too many members.
    Bomb,
}

impl ImportFileError {
    /// The stable code the interface translates.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "import.too_large",
            Self::NotZip => "import.not_zip",
            Self::EntryMissing => "import.entry_missing",
            Self::UnsafeName => "import.unsafe_name",
            Self::Bomb => "import.bomb",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::TooLarge => "The file is larger than an import reads",
            Self::NotZip => "The file is not a readable ZIP archive",
            Self::EntryMissing => "The archive does not contain the file the import reads",
            Self::UnsafeName => "The archive contains a member with an unsafe name",
            Self::Bomb => "The archive inflates far beyond its size and is refused",
        }
    }
}

impl std::fmt::Display for ImportFileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for ImportFileError {}

impl From<ImportFileError> for ApiError {
    fn from(error: ImportFileError) -> Self {
        match error {
            ImportFileError::TooLarge => ApiError::payload_too_large(error.code(), error.message()),
            _ => ApiError::bad_request(error.code(), error.message()),
        }
    }
}

/// The four bytes every ZIP with at least one member starts with, and those of an empty one.
const ZIP_SIGNATURES: [&[u8]; 2] = [b"PK\x03\x04", b"PK\x05\x06"];

/// Whether these bytes are a ZIP archive, by signature.
#[must_use]
pub fn is_zip(bytes: &[u8]) -> bool {
    ZIP_SIGNATURES
        .iter()
        .any(|signature| bytes.starts_with(signature))
}

/// Takes the first member `wanted` accepts out of a ZIP archive, inflated to at most `max_entry`
/// bytes.
///
/// `wanted` sees each file member's name with `/` as the separator. Every name in the archive is
/// checked, not only the wanted one: an archive that carries a climbing or absolute name was not
/// written by the program it claims to come from, and is refused whole. The member's declared
/// size is a claim; it is read one byte past `max_entry`, and that byte is what refuses a member
/// that declared less than it holds.
pub fn zip_entry(
    bytes: &[u8],
    wanted: &dyn Fn(&str) -> bool,
    max_entry: u64,
) -> Result<Vec<u8>, ImportFileError> {
    if !is_zip(bytes) {
        return Err(ImportFileError::NotZip);
    }
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(ImportFileError::TooLarge);
    }
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| ImportFileError::NotZip)?;
    if archive.len() > MAX_ENTRIES {
        return Err(ImportFileError::Bomb);
    }
    let mut found = None;
    for index in 0..archive.len() {
        let raw = archive
            .by_index_raw(index)
            .map_err(|_| ImportFileError::NotZip)?;
        let name = raw
            .name()
            .map_err(|_| ImportFileError::UnsafeName)?
            .replace('\\', "/");
        if !is_safe_name(&name) {
            return Err(ImportFileError::UnsafeName);
        }
        if found.is_none() && !raw.is_dir() && wanted(&name) {
            found = Some((index, raw.size(), raw.compressed_size(), raw.encrypted()));
        }
    }
    let (index, size, compressed, encrypted) = found.ok_or(ImportFileError::EntryMissing)?;
    if encrypted {
        return Err(ImportFileError::NotZip);
    }
    if size > max_entry {
        return Err(ImportFileError::TooLarge);
    }
    if size > RATIO_FLOOR && size / compressed.max(1) > MAX_RATIO {
        return Err(ImportFileError::Bomb);
    }
    let member = archive
        .by_index(index)
        .map_err(|_| ImportFileError::NotZip)?;
    let mut content = Vec::new();
    member
        .take(max_entry.saturating_add(1))
        .read_to_end(&mut content)
        .map_err(|_| ImportFileError::NotZip)?;
    if content.len() as u64 > max_entry || content.len() as u64 > size {
        content.zeroize();
        return Err(ImportFileError::Bomb);
    }
    Ok(content)
}

/// A member name that stays inside the archive: relative, without `..`, without a drive letter
/// or a NUL.
fn is_safe_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains('\0') {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return false;
    }
    !name.split('/').any(|part| part == "..")
}

/// The file of an import as a JSON body: what the multipart form carries, by the same names.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportFileUpload {
    /// The file's bytes, base64 with the standard alphabet. Padding is optional and line breaks
    /// are ignored. At most 16 MiB once decoded.
    #[schema(write_only)]
    pub content: String,
    /// The file's name, as a browser upload carries it.
    #[serde(default)]
    pub file_name: Option<String>,
    /// The takeover's choices, a JSON document of the route's own shape; the preview reads none.
    #[serde(default)]
    pub choices: Option<String>,
}

/// An import route's body before it is read.
pub type ImportFileBody = JsonOrMultipart<ImportFileUpload>;

/// The file of an import, read; its bytes are zeroed when it is dropped.
pub struct ImportFile {
    pub file_name: Option<String>,
    pub bytes: Zeroizing<Vec<u8>>,
    /// The `choices` field, unread.
    pub choices: Option<String>,
}

impl std::fmt::Debug for ImportFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ImportFile")
            .field("file_name", &self.file_name)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

/// Reads an import route's body: the `file` part (or `content`) and the `choices` beside it.
///
/// A file over [`MAX_ARCHIVE_BYTES`] is refused under `import.too_large`; a body without one under
/// `import.file_missing`.
pub async fn read_import_file(body: ImportFileBody) -> Result<ImportFile, ApiError> {
    match body {
        JsonOrMultipart::Json(mut upload) => {
            let decoded = decode_content(&upload.content);
            upload.content.zeroize();
            Ok(ImportFile {
                file_name: upload.file_name,
                bytes: decoded?,
                choices: upload.choices,
            })
        }
        JsonOrMultipart::Multipart(multipart) => read_multipart(multipart).await,
    }
}

fn decode_content(content: &str) -> Result<Zeroizing<Vec<u8>>, ApiError> {
    let encoded = content
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .count();
    if encoded > MAX_ARCHIVE_BYTES.div_ceil(3) * 4 {
        return Err(ImportFileError::TooLarge.into());
    }
    let bytes = Zeroizing::new(crate::container_upload::decode_base64(
        content,
        MAX_ARCHIVE_BYTES,
    )?);
    if bytes.is_empty() {
        return Err(file_missing());
    }
    Ok(bytes)
}

async fn read_multipart(mut multipart: Multipart) -> Result<ImportFile, ApiError> {
    let invalid = |error: axum::extract::multipart::MultipartError| {
        ApiError::bad_request("request.multipart_invalid", error.to_string())
    };
    let mut file_name = None;
    let mut bytes = None;
    let mut choices = None;
    while let Some(field) = multipart.next_field().await.map_err(invalid)? {
        match field.name() {
            Some("file") => {
                file_name = field.file_name().map(str::to_owned);
                // Converted without a copy when the buffer is not shared, so the zeroing below
                // reaches the bytes the request carried.
                let read = Zeroizing::new(Vec::<u8>::from(field.bytes().await.map_err(invalid)?));
                if read.len() > MAX_ARCHIVE_BYTES {
                    return Err(ImportFileError::TooLarge.into());
                }
                bytes = Some(read);
            }
            Some("choices") => choices = Some(field.text().await.map_err(invalid)?),
            _ => {}
        }
    }
    let bytes = bytes
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(file_missing)?;
    Ok(ImportFile {
        file_name,
        bytes,
        choices,
    })
}

fn file_missing() -> ApiError {
    ApiError::bad_request(
        "import.file_missing",
        "The request carries no file to import",
    )
}

/// The bytes of a text file as UTF-8, a leading byte order mark dropped; the copy is zeroed when
/// it is dropped. Over [`MAX_TEXT_BYTES`] is `import.too_large`, anything else `import.not_utf8`.
pub fn utf8_text(bytes: &[u8]) -> Result<Zeroizing<String>, ApiError> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(ImportFileError::TooLarge.into());
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ApiError::bad_request("import.not_utf8", "The file is not UTF-8 text"))?;
    Ok(Zeroizing::new(text.to_owned()))
}

#[cfg(test)]
#[path = "import_upload_tests.rs"]
mod tests;
