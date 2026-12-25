//! The `/flash/addcrypted2` payload: base64 of AES-128-CBC, the key doubling as the IV.

use aes::Aes128;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::{
    Decryptor,
    cipher::{
        BlockModeDecrypt, KeyIvInit,
        block_padding::{NoPadding, Padding, Pkcs7},
    },
};

use crate::{Refusal, RefusalKind, evaluator};

/// Largest encrypted payload once decoded; its base64 may be twice as long before it is refused.
pub const MAX_CRYPTED_BYTES: usize = 8 * 1024 * 1024;

/// The block AES-128 works in, and the most zero bytes a sender fills one with.
const BLOCK_BYTES: usize = 16;

/// Reads the key out of `jk`, then decrypts `crypted` into the text that names the links.
///
/// The key comes first, as it always did in the agent: a `jk` the sandbox refuses is reported as
/// that whatever the payload holds.
pub async fn decrypt(crypted: &str, jk: &str) -> Result<String, Refusal> {
    let key = evaluator::resolve_key(jk, evaluator::installed()).await?;
    decrypt_with(crypted, &key)
}

/// [`decrypt`] with the key already in hand.
///
/// The text comes back without its padding, of which there are two in use: PKCS#7, and the zero
/// bytes the published example for this format fills its last block with ([`unpadded_text`]).
pub fn decrypt_with(crypted: &str, key: &[u8; 16]) -> Result<String, Refusal> {
    if crypted.len() > MAX_CRYPTED_BYTES * 2 {
        return Err(Refusal::new(
            RefusalKind::TooLarge,
            anyhow::anyhow!("CNL encrypted payload exceeds its size limit"),
        ));
    }
    let mut payload = STANDARD
        .decode(crypted.trim())
        .map_err(|error| Refusal::new(RefusalKind::InvalidPayload, error))?;
    if payload.len() > MAX_CRYPTED_BYTES {
        return Err(Refusal::new(
            RefusalKind::TooLarge,
            anyhow::anyhow!("CNL encrypted payload exceeds its size limit"),
        ));
    }
    let invalid =
        |reason: &'static str| Refusal::new(RefusalKind::InvalidPayload, anyhow::anyhow!(reason));
    let decrypted = Decryptor::<Aes128>::new_from_slices(key, key)
        .map_err(|error| Refusal::new(RefusalKind::InvalidKey, anyhow::Error::new(error)))?
        .decrypt_padded::<NoPadding>(&mut payload)
        .map_err(|_| invalid("CNL payload is not made of whole blocks"))?;
    let Some(kept) = pkcs7_length(decrypted) else {
        return unpadded_text(decrypted)
            .map(str::to_owned)
            .ok_or_else(|| invalid("invalid CNL padding"));
    };
    std::str::from_utf8(&decrypted[..kept])
        // Filled with zero bytes first and padded then: they are no part of the last link.
        .map(|text| text.trim_end_matches('\0').to_owned())
        .map_err(|error| Refusal::new(RefusalKind::InvalidPayload, error))
}

/// How much of `decrypted` stands before its PKCS#7 padding; `None` when it has none.
fn pkcs7_length(decrypted: &[u8]) -> Option<usize> {
    let (before, last) = decrypted.split_last_chunk::<BLOCK_BYTES>()?;
    let kept = Pkcs7::raw_unpad(last).ok()?;
    Some(before.len() + kept.len())
}

/// The text of a payload without PKCS#7: at most one block of zero bytes behind it, none when the
/// text ends with a block.
///
/// PKCS#7 also tells a wrong key apart. Here the text has to: it is taken only when all of it is
/// readable and it names a link, which the bytes another key leaves behind do not.
fn unpadded_text(decrypted: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(decrypted).ok()?;
    let kept = text.trim_end_matches('\0');
    let readable = kept
        .chars()
        .all(|character| !character.is_control() || matches!(character, '\r' | '\n' | '\t'));
    let names_a_link = kept.contains("://") || kept.contains("magnet:?");
    (text.len() - kept.len() <= BLOCK_BYTES && readable && names_a_link).then_some(kept)
}
