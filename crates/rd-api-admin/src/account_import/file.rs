//! Reading the account file: decrypt it, check it, and keep five fields of every account.
//!
//! The file is AES-128-CBC with PKCS#7 padding, the key doubling as the IV, and holds UTF-8 JSON:
//! an object whose keys are host names and whose values are lists of accounts. Of an account only
//! `hoster`, `user`, `password`, `enabled` and `hosterHistory` are kept; everything else -- the
//! plugin's cookies and tokens among it -- is skipped while parsing and never stored.
//!
//! A refusal never quotes the file: the parser's own message can carry a value it met, so every
//! refusal is one of the fixed [`FileRefusal`]s.
//!
//! Read for the behaviour: JDownloader, `AccountSettings.java` (GPL-3.0).

use std::collections::BTreeMap;

use aes::Aes128;
use cbc::{
    Decryptor,
    cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7},
};
use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

/// The account file's name inside the program's `cfg/` folder.
pub const ACCOUNT_FILE_NAME: &str = "org.jdownloader.settings.AccountSettings.accounts.ejs";

/// Format constant of the file being read, not a secret of this service: the 16 bytes the
/// program that writes the account file encrypts it with, published in its source as the
/// storage annotation of its account list. The same bytes serve as key and as IV.
pub(super) const ACCOUNT_FILE_KEY: [u8; 16] =
    [1, 6, 4, 5, 2, 7, 4, 3, 12, 61, 14, 75, 254, 249, 212, 33];

/// The largest account file read, on its own or out of a backup.
pub const MAX_ACCOUNT_FILE_BYTES: usize = 4 * 1024 * 1024;

/// Why an account file was refused. Each has its stable code; none carries the file's content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileRefusal {
    TooLarge,
    /// Empty, or not a whole number of cipher blocks: cut off.
    Length,
    /// The padding is wrong: damaged, changed, or not this kind of file.
    Padding,
    NotUtf8,
    NotJson,
    /// JSON, but not an object of host names and account lists.
    Shape,
}

impl FileRefusal {
    #[must_use]
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::TooLarge => "account_import.too_large",
            Self::Length => "account_import.length_invalid",
            Self::Padding => "account_import.padding_invalid",
            Self::NotUtf8 => "account_import.not_utf8",
            Self::NotJson => "account_import.not_json",
            Self::Shape => "account_import.shape_invalid",
        }
    }

    /// English text for a client without the catalogue; fixed, never the file's content.
    #[must_use]
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::TooLarge => "The account file exceeds the size an import may carry",
            Self::Length => "The account file is empty or cut off",
            Self::Padding => "The account file could not be decrypted",
            Self::NotUtf8 => "The decrypted account file is not text",
            Self::NotJson => "The decrypted account file is not JSON",
            Self::Shape => "The account file does not hold a list of accounts",
        }
    }
}

/// One account as the file holds it, reduced to what the import uses.
///
/// No derived `Debug`: the password must never reach a log line, and a derived `Debug` is how a
/// value ends up in one.
pub(crate) struct SourceAccount {
    /// The key the account was filed under, lower case.
    pub host: String,
    /// The account's own `hoster` field, lower case, when it differs from nothing.
    pub hoster: Option<String>,
    pub user: String,
    pub password: Zeroizing<String>,
    pub enabled: bool,
    /// Domains the hoster had before (`hosterHistory`), lower case.
    pub history: Vec<String>,
}

impl std::fmt::Debug for SourceAccount {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SourceAccount")
            .field("host", &self.host)
            .field("user", &self.user)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// The fields of an account the file may carry; every other one is skipped by the parser.
#[derive(Deserialize)]
struct RawAccount {
    #[serde(default)]
    hoster: Option<String>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default, rename = "hosterHistory")]
    hoster_history: Option<serde_json::Value>,
}

impl Drop for RawAccount {
    fn drop(&mut self) {
        if let Some(password) = self.password.as_mut() {
            password.zeroize();
        }
    }
}

/// Decrypts and reads an account file, in file order: hosts sorted, each host's list as written.
pub(crate) fn read_account_file(bytes: &[u8]) -> Result<Vec<SourceAccount>, FileRefusal> {
    if bytes.len() > MAX_ACCOUNT_FILE_BYTES {
        return Err(FileRefusal::TooLarge);
    }
    if bytes.is_empty() || !bytes.len().is_multiple_of(16) {
        return Err(FileRefusal::Length);
    }
    let mut buffer = Zeroizing::new(bytes.to_vec());
    let plain = Decryptor::<Aes128>::new_from_slices(&ACCOUNT_FILE_KEY, &ACCOUNT_FILE_KEY)
        .map_err(|_| FileRefusal::Length)?
        .decrypt_padded::<Pkcs7>(&mut buffer)
        .map_err(|_| FileRefusal::Padding)?;
    let text = std::str::from_utf8(plain).map_err(|_| FileRefusal::NotUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    parse(text)
}

fn parse(text: &str) -> Result<Vec<SourceAccount>, FileRefusal> {
    let root: BTreeMap<String, Option<Vec<RawAccount>>> =
        serde_json::from_str(text).map_err(|error| match error.classify() {
            serde_json::error::Category::Data => FileRefusal::Shape,
            _ => FileRefusal::NotJson,
        })?;
    let mut accounts = Vec::new();
    for (host, list) in root {
        let host = normalize_host(&host);
        for mut raw in list.unwrap_or_default() {
            accounts.push(SourceAccount {
                host: host.clone(),
                hoster: raw
                    .hoster
                    .take()
                    .map(|value| normalize_host(&value))
                    .filter(|value| !value.is_empty()),
                user: raw.user.take().unwrap_or_default().trim().to_owned(),
                password: Zeroizing::new(raw.password.take().unwrap_or_default()),
                enabled: raw.enabled.unwrap_or(true),
                history: history(raw.hoster_history.take()),
            });
        }
    }
    Ok(accounts)
}

/// `hosterHistory` as a list of host names; anything else in it is ignored.
fn history(value: Option<serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(normalize_host)
            .filter(|host| !host.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Lower case, trimmed, without a leading `www.`.
pub(super) fn normalize_host(value: &str) -> String {
    let lower = value.trim().to_ascii_lowercase();
    lower
        .strip_prefix("www.")
        .map_or(lower.clone(), str::to_owned)
}

/// Writes an account file the way the program does, for the import tests (RD-1590-01).
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn seal_account_file(plain: &[u8]) -> Vec<u8> {
    use cbc::{Encryptor, cipher::BlockModeEncrypt};
    let mut buffer = vec![0_u8; plain.len() + 16];
    buffer[..plain.len()].copy_from_slice(plain);
    Encryptor::<Aes128>::new_from_slices(&ACCOUNT_FILE_KEY, &ACCOUNT_FILE_KEY)
        .expect("a 16-byte key")
        .encrypt_padded::<Pkcs7>(&mut buffer, plain.len())
        .expect("room for the padding")
        .to_vec()
}
