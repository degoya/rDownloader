//! What the two routes take and answer.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::mapping::AccountImportStatus;

/// The account file as a JSON body, for a tool or a script: the preview's request.
///
/// No `Debug`: the content is the encrypted file with every password in it.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AccountImportPreviewRequest {
    /// The account file (`.ejs`) or a backup holding it (`.jd2backup`, a ZIP), base64 with the
    /// standard alphabet. At most 48 MiB once decoded.
    #[schema(write_only)]
    pub content: String,
    /// The file's name; a `.jd2backup` or `.zip` name is read as a backup.
    #[serde(default)]
    pub file_name: Option<String>,
}

/// The second step: the same file again, and the entries to take over.
///
/// Nothing decrypted is kept between the preview and this request (owner, 2026-12-15), so the
/// file comes again and the passwords never travel back from the client.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AccountImportRequest {
    /// As in the preview.
    #[schema(write_only)]
    pub content: String,
    /// The uploaded file's name, to tell an account file from a backup.
    #[serde(default)]
    pub file_name: Option<String>,
    /// The preview's `entry` numbers to take over.
    pub entries: Vec<u32>,
    /// Check every account created, as `POST /api/v1/accounts/{id}/test` does.
    #[serde(default)]
    pub check: bool,
}

/// One account of the file, without its password.
#[derive(Debug, Serialize, ToSchema)]
pub struct AccountImportEntry {
    /// The account's number in the file; the import names it.
    pub entry: u32,
    /// The host name the file files it under.
    pub host: String,
    /// The provider's slug, when one was found.
    pub provider: Option<String>,
    /// The provider's display name here, when one is installed.
    pub provider_name: Option<String>,
    /// The account's user name as the file holds it; may be empty.
    pub username: String,
    /// Whether the account was switched on in the file.
    pub enabled: bool,
    /// Whether it can be taken over, and if not, why.
    pub status: AccountImportStatus,
    /// Ticked at first: importable and switched on.
    pub selected: bool,
}

/// The preview: every account of the file. Never a password, a key or a cookie.
#[derive(Debug, Serialize, ToSchema)]
pub struct AccountImportPreview {
    /// Every account of the file, in file order.
    pub entries: Vec<AccountImportEntry>,
}

/// What became of one entry of the selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountImportOutcome {
    Created,
    /// Not importable (any more): `status` says why.
    Skipped,
    /// Creating it failed: `code` says why.
    Failed,
}

/// One entry of the selection, after the import.
#[derive(Serialize, ToSchema)]
pub struct AccountImportResult {
    /// The entry's number in the preview.
    pub entry: u32,
    /// Created, skipped or failed.
    pub outcome: AccountImportOutcome,
    /// The entry's status as in the preview.
    pub status: AccountImportStatus,
    /// The account created here, when `outcome` is `created`.
    pub account_id: Option<rd_core::AccountId>,
    /// Why creating it failed.
    pub code: Option<String>,
    /// The check's answer, when one was asked for and it answered.
    pub check: Option<crate::dto::AccountTestResponse>,
    /// The check's refusal code, when it did not.
    pub check_code: Option<String>,
}

/// The import's answer, one row per entry of the selection, in its order.
#[derive(Serialize, ToSchema)]
pub struct AccountImportResponse {
    /// One result per entry asked for, in the order asked.
    pub results: Vec<AccountImportResult>,
}
