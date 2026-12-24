//! The codes this plugin's failures carry; `locales/` translates each of them.

/// The server answered a request with an error.
pub const UPLOAD_REJECTED: &str = "webdav_storage.upload_rejected";
/// A password is stored for the destination and no user name; nothing was sent.
pub const USERNAME_MISSING: &str = "webdav_storage.username_missing";
/// The file is larger than [`crate::target::MAX_FILE_BYTES`]; nothing was sent.
pub const FILE_TOO_LARGE: &str = "webdav_storage.file_too_large";
/// The server holds another number of bytes than the file has.
pub const SIZE_MISMATCH: &str = "webdav_storage.size_mismatch";
/// The server holds something under the address and does not say how large it is.
pub const SIZE_UNKNOWN: &str = "webdav_storage.size_unknown";
