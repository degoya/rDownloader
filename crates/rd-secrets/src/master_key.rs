//! The fallback `master.key` beside the vault, read so that only a missing file means "no key"
//! (RD-1560-01).
//!
//! Every other read failure -- a file the service account may not read, an I/O error -- used to
//! count as "no key" too. The start then minted a new master key and, where an OS keyring is
//! reachable, stored it there, and from then on that key won: every entry sealed under the one in
//! the file stayed undecryptable. Without a keyring the start failed on the exclusive create with
//! a message about an existing file. Such a read now ends the start with its own code and the
//! path, and nothing is minted, stored or replaced.

use std::path::{Path, PathBuf};

use anyhow::Result;

/// The stable code a start ends with when the fallback master key file cannot be read.
pub const MASTER_KEY_UNREADABLE: &str = "secret.master_key_unreadable";

/// The fallback master key file is there, or may be, but reading it failed. No key was minted and
/// the file was not replaced.
#[derive(Debug)]
pub struct MasterKeyUnreadable {
    path: PathBuf,
    error: std::io::Error,
}

impl MasterKeyUnreadable {
    /// The file that could not be read.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl std::fmt::Display for MasterKeyUnreadable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{MASTER_KEY_UNREADABLE}: the vault master key file {} cannot be read ({}). Give the \
             account the service runs as read access to it, or restore it from a backup; then \
             start the service again. No new key was created and nothing in the vault was \
             changed.",
            self.path.display(),
            self.error
        )
    }
}

impl std::error::Error for MasterKeyUnreadable {}

/// The master key in the file at `path`; `None` only when no such file exists.
pub(crate) async fn read_master_key_file(path: &Path) -> Result<Option<[u8; 32]>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => bytes
            .try_into()
            .map(Some)
            .map_err(|_| anyhow::anyhow!("invalid fallback master key length")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(anyhow::Error::new(MasterKeyUnreadable {
            path: path.to_owned(),
            error,
        })),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use base64::{Engine, engine::general_purpose::STANDARD};

    use crate::{Keyring, master_key_from};

    fn empty_keyring() -> anyhow::Result<Option<[u8; 32]>> {
        Ok(None)
    }

    fn entries(directory: &std::path::Path) -> usize {
        std::fs::read_dir(directory)
            .expect("read directory")
            .count()
    }

    /// RD-1560-01: a `master.key` the service may not read (EACCES) beside an empty keyring ends
    /// the start with its own code naming the file; the keyring is not written and the file is
    /// not replaced. Skipped where the permission does not hold, as for root.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unreadable_master_key_file_ends_the_start_and_mints_nothing() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::{MASTER_KEY_UNREADABLE, MasterKeyUnreadable};
        use crate::SecretStore;

        static WRITES: AtomicUsize = AtomicUsize::new(0);
        fn counting(_encoded: &str) -> bool {
            WRITES.fetch_add(1, Ordering::SeqCst);
            true
        }

        let directory = tempfile::tempdir().expect("tempdir");
        let key_file = directory.path().join("master.key");
        std::fs::write(&key_file, [7_u8; 32]).expect("master key");
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o000))
            .expect("make the key unreadable");
        if std::fs::read(&key_file).is_ok() {
            eprintln!("skipped: this account reads a file without read permission (root)");
            return;
        }

        let keyring = Keyring {
            read: empty_keyring,
            write: counting,
        };
        for keyring in [Some(keyring), None] {
            let error = master_key_from(directory.path(), keyring)
                .await
                .expect_err("the start ends");
            let unreadable = error
                .downcast_ref::<MasterKeyUnreadable>()
                .expect("its own error");
            assert_eq!(unreadable.path(), key_file.as_path());
            let message = error.to_string();
            assert!(message.starts_with(MASTER_KEY_UNREADABLE), "{message}");
            assert!(
                message.contains(&key_file.display().to_string()),
                "{message}"
            );
        }
        // The public way in ends the same.
        let error = SecretStore::open(directory.path().to_owned())
            .await
            .err()
            .expect("open fails");
        assert!(
            error.downcast_ref::<MasterKeyUnreadable>().is_some(),
            "{error:#}"
        );

        assert_eq!(WRITES.load(Ordering::SeqCst), 0, "the keyring was written");
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600))
            .expect("restore");
        assert_eq!(std::fs::read(&key_file).expect("read"), [7_u8; 32]);
        assert_eq!(
            entries(directory.path()),
            1,
            "nothing was written beside it"
        );
    }

    /// A missing `master.key` still mints exactly one key: into the file without a keyring, into
    /// the keyring once where it takes it, and into the file where it refuses.
    #[tokio::test]
    async fn a_missing_master_key_file_mints_exactly_one_key() {
        static STORED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn storing(encoded: &str) -> bool {
            STORED.lock().expect("lock").push(encoded.to_owned());
            true
        }
        fn refusing(_encoded: &str) -> bool {
            false
        }

        let directory = tempfile::tempdir().expect("tempdir");
        let key_file = directory.path().join("master.key");
        let minted = master_key_from(directory.path(), None)
            .await
            .expect("minted");
        assert_eq!(std::fs::read(&key_file).expect("key file"), minted);
        assert_eq!(entries(directory.path()), 1);
        let again = master_key_from(directory.path(), None)
            .await
            .expect("read back");
        assert_eq!(again, minted, "a second start mints no other key");
        assert_eq!(entries(directory.path()), 1);

        let directory = tempfile::tempdir().expect("tempdir");
        let stored = Keyring {
            read: empty_keyring,
            write: storing,
        };
        let minted = master_key_from(directory.path(), Some(stored))
            .await
            .expect("minted");
        let writes = STORED.lock().expect("lock").clone();
        assert_eq!(writes.len(), 1, "one keyring write");
        assert_eq!(STANDARD.decode(&writes[0]).expect("base64"), minted);
        assert_eq!(entries(directory.path()), 0, "no file beside a keyring key");

        let directory = tempfile::tempdir().expect("tempdir");
        let refused = Keyring {
            read: empty_keyring,
            write: refusing,
        };
        let minted = master_key_from(directory.path(), Some(refused))
            .await
            .expect("minted");
        assert_eq!(
            std::fs::read(directory.path().join("master.key")).expect("key file"),
            minted
        );
        assert_eq!(entries(directory.path()), 1);
    }
}
