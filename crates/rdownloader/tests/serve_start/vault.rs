//! Which start of a real `rdownloader serve` sweeps the vault (RD-1640-13): one on its own
//! database removes what nothing names, one whose database was missing or whose update could not
//! be taken back removes nothing. The port is held, so every start ends right after the store
//! opened and the vault was or was not swept.

use std::path::PathBuf;

use rd_update::InstallKind;
use rd_update::install::{Journal, Phase, Plan};

use super::{PROGRAM, start_on_a_held_port};

const DATABASE: &str = "rdownloader.sqlite3";
/// Says that the vault is not swept, and why.
const KEPT_FILE: &str = "vault-kept.txt";

pub(super) struct Installation {
    root: tempfile::TempDir,
    /// The executable a start runs.
    program: PathBuf,
}

impl Installation {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        Self::with_program(root, PathBuf::from(PROGRAM))
    }

    pub(super) fn with_program(root: tempfile::TempDir, program: PathBuf) -> Self {
        let installation = Self { root, program };
        for folder in [
            installation.data().join("scripts"),
            installation.data().join("secrets"),
            installation.root.path().join("no-bundled-plugins"),
        ] {
            std::fs::create_dir_all(folder).expect("folder");
        }
        installation
    }

    pub(super) fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    pub(super) fn database(&self) -> PathBuf {
        self.data().join(DATABASE)
    }

    /// An entry of the vault no row names.
    pub(super) fn stored_credential(&self) -> PathBuf {
        let path = self
            .data()
            .join("secrets")
            .join("0190a000-0000-7000-8000-000000000001.secret");
        std::fs::write(&path, "{}").expect("entry");
        path
    }

    /// The journal of an update to a later version, just handed over, with a copy of the
    /// database from before it at the path it names.
    pub(super) fn update(&self) -> Journal {
        let data = self.data();
        std::fs::create_dir_all(data.join("pre-update")).expect("folder");
        Journal::begin(Plan {
            kind: InstallKind::Portable,
            from_version: env!("CARGO_PKG_VERSION").to_owned(),
            target_version: "999.0.0".to_owned(),
            artifact: self.root.path().join("rdownloader.tar.gz"),
            sha256: "00".repeat(32),
            size: 1,
            install_dir: self.root.path().to_path_buf(),
            executable: format!("rdownloader{}", std::env::consts::EXE_SUFFIX),
            database: self.database(),
            database_copy: Some(data.join("pre-update").join("copy.sqlite3")),
            data_dir: data,
            service_pid: 1,
            service_args: vec!["serve".to_owned()],
            service_cwd: self.root.path().to_path_buf(),
            health_timeout_secs: 90,
            previous_installer: None,
            previous_installer_sha256: None,
        })
    }

    /// An update that failed and could not be taken back.
    fn failed_roll_back(&self) {
        self.update()
            .end(Phase::Failed, "update.rollback_failed", "the test says so")
            .expect("journal");
    }

    /// One start, which ends at the port another program holds or before; what it wrote.
    pub(super) fn start(&self) -> String {
        let held = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a port");
        let port = held.local_addr().expect("held address").port();
        let (status, output) = start_on_a_held_port(&self.program, self.root.path(), port);
        assert!(!status.success(), "{output}");
        output
    }

    /// A start that got as far as the port.
    pub(super) fn start_on_the_store(&self) -> String {
        let output = self.start();
        assert!(output.contains("listen on 127.0.0.1:"), "{output}");
        output
    }
}

#[test]
fn an_ordinary_start_removes_what_nothing_names() {
    let installation = Installation::new();
    // The first start of all: an empty vault, so nothing holds the later ones back.
    installation.start_on_the_store();
    assert!(!installation.data().join(KEPT_FILE).exists());
    let orphan = installation.stored_credential();
    let output = installation.start_on_the_store();
    assert!(!orphan.exists(), "{output}");
}

#[test]
fn a_new_database_beside_a_filled_vault_keeps_the_vault() {
    let installation = Installation::new();
    let credential = installation.stored_credential();
    let output = installation.start_on_the_store();
    assert!(installation.database().is_file(), "{output}");
    assert!(credential.exists(), "{output}");
    assert!(output.contains(KEPT_FILE), "the log says why\n{output}");
    // The database is there now, and as empty as before: the next start keeps the vault too.
    let output = installation.start_on_the_store();
    assert!(credential.exists(), "{output}");
    assert!(output.contains(KEPT_FILE), "the log says why\n{output}");

    // Deleting the file is the way to let the entries go.
    std::fs::remove_file(installation.data().join(KEPT_FILE)).expect("file");
    let output = installation.start_on_the_store();
    assert!(!credential.exists(), "{output}");
}

/// A start stopped right after it created the file leaves it without a byte.
#[test]
fn a_database_file_without_a_byte_counts_as_none() {
    let installation = Installation::new();
    let credential = installation.stored_credential();
    std::fs::write(installation.database(), "").expect("empty file");
    let output = installation.start_on_the_store();
    assert!(credential.exists(), "{output}");
}

/// `doctor` opens the database too, and with it creates a missing one: the start after it finds
/// an empty database that was there before.
#[test]
fn a_database_doctor_created_keeps_the_vault() {
    let installation = Installation::new();
    let credential = installation.stored_credential();
    let answer = std::process::Command::new(PROGRAM)
        .arg("doctor")
        .arg("--database")
        .arg(installation.database())
        .arg("--downloads")
        .arg(installation.data().join("downloads"))
        .current_dir(installation.data())
        .output()
        .expect("run doctor");
    assert!(
        installation.database().is_file(),
        "{}",
        String::from_utf8_lossy(&answer.stderr)
    );
    let output = installation.start_on_the_store();
    assert!(credential.exists(), "{output}");
}

#[test]
fn a_failed_roll_back_keeps_the_vault() {
    let installation = Installation::new();
    installation.start_on_the_store();
    let credential = installation.stored_credential();
    installation.failed_roll_back();
    let output = installation.start_on_the_store();
    assert!(credential.exists(), "{output}");
}

#[test]
fn a_failed_roll_back_without_a_database_ends_the_start_and_says_where_the_copies_are() {
    let installation = Installation::new();
    let credential = installation.stored_credential();
    installation.failed_roll_back();
    let output = installation.start();
    assert!(!installation.database().exists(), "{output}");
    assert!(credential.exists(), "{output}");
    for part in ["copy.sqlite3", "replaced-database", "journal.json"] {
        assert!(output.contains(part), "{part} is not named\n{output}");
    }

    // The way to a fresh start the message names: without the journal the service starts.
    std::fs::remove_file(Journal::path(&installation.data())).expect("journal");
    let output = installation.start_on_the_store();
    assert!(installation.database().is_file(), "{output}");
    assert!(credential.exists(), "{output}");
}
