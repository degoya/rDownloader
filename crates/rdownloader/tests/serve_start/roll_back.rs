//! A roll-back of an update stopped at each of its steps, and the real start after it
//! (RD-1640-13): the database from before the update is back with what it holds, and the
//! credential it names is still in the vault after that start's sweep.

use std::path::{Path, PathBuf};

use rd_db::Database;
use rd_update::install::{Journal, Phase};

use super::{PROGRAM, vault::Installation};

const NEW_DATABASE: &str = "the new version's database";
const SETTING: &str = "captcha";

struct RollBack {
    installation: Installation,
    credential: PathBuf,
}

impl RollBack {
    /// The program files are the previous version's again, and the journal says that the update
    /// is being taken back; the new version's database is still in place.
    async fn begun() -> Self {
        // The start acts on a journal only when it runs from that installation's folder. Beside
        // the build, so the program is a link and not a copy of it.
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(folder).expect("folder");
        let root = tempfile::tempdir_in(folder).expect("tempdir");
        let program = root
            .path()
            .join(format!("rdownloader{}", std::env::consts::EXE_SUFFIX));
        if std::fs::hard_link(PROGRAM, &program).is_err() {
            std::fs::copy(PROGRAM, &program).expect("program");
        }
        let installation = Installation::with_program(root, program);
        let credential = installation.stored_credential();
        let mut journal = installation.update();
        journal.new_started = true;
        journal.reason = Some("update.not_confirmed".to_owned());
        journal.advance(Phase::RollingBack).expect("journal");

        let copy = journal.plan.database_copy.clone().expect("copy");
        let database = Database::open(&copy).await.expect("database");
        database
            .set_setting(SETTING.to_owned(), named(&credential))
            .await
            .expect("setting");
        database.checkpoint_wal().await.expect("checkpoint");
        database.close().await.expect("close");
        std::fs::write(installation.database(), NEW_DATABASE).expect("database");
        std::fs::write(beside(&installation, "-wal"), "its journal").expect("journal file");
        Self {
            installation,
            credential,
        }
    }

    fn copy(&self) -> PathBuf {
        self.installation
            .data()
            .join("pre-update")
            .join("copy.sqlite3")
    }

    fn aside(&self) -> PathBuf {
        self.installation
            .data()
            .join("update")
            .join("replaced-database")
    }

    fn copied(&self) {
        std::fs::copy(self.copy(), beside(&self.installation, ".restoring")).expect("copy");
    }

    fn moved(&self, suffix: &str) {
        std::fs::create_dir_all(self.aside()).expect("folder");
        let from = beside(&self.installation, suffix);
        let to = self.aside().join(from.file_name().expect("name"));
        std::fs::rename(from, to).expect("move");
    }

    /// The database from before the update with its content, and the credential it names.
    async fn assert_nothing_lost(&self, output: &str) {
        assert!(self.credential.exists(), "{output}");
        let database = Database::open(self.installation.database())
            .await
            .expect("the previous version's database");
        let setting = database.get_setting(SETTING).await.expect("read");
        database.close().await.expect("close");
        assert_eq!(setting, Some(named(&self.credential)), "{output}");
    }

    async fn start_ends_it(&self) {
        let output = self.installation.start_on_the_store();
        self.assert_nothing_lost(&output).await;
        assert_eq!(
            std::fs::read_to_string(self.aside().join("rdownloader.sqlite3"))
                .ok()
                .as_deref(),
            Some(NEW_DATABASE),
            "{output}"
        );
        assert!(!beside(&self.installation, ".restoring").exists());
    }
}

/// What the setting holds: the vault reference of the entry at `credential`.
fn named(credential: &Path) -> serde_json::Value {
    let id = credential
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("name");
    serde_json::json!({ "solver": "none", "api_key_ref": format!("vault://{id}") })
}

fn beside(installation: &Installation, suffix: &str) -> PathBuf {
    installation
        .data()
        .join(format!("rdownloader.sqlite3{suffix}"))
}

#[tokio::test]
async fn a_start_after_a_stop_before_the_copy() {
    RollBack::begun().await.start_ends_it().await;
}

#[tokio::test]
async fn a_start_after_a_stop_while_the_copy_is_written() {
    let roll_back = RollBack::begun().await;
    std::fs::write(beside(&roll_back.installation, ".restoring"), "SQLite fo").expect("half");
    roll_back.start_ends_it().await;
}

#[tokio::test]
async fn a_start_after_a_stop_before_the_database_moved() {
    let roll_back = RollBack::begun().await;
    roll_back.copied();
    roll_back.start_ends_it().await;
}

#[tokio::test]
async fn a_start_after_a_stop_between_the_database_and_its_journal() {
    let roll_back = RollBack::begun().await;
    roll_back.copied();
    roll_back.moved("");
    roll_back.start_ends_it().await;
}

#[tokio::test]
async fn a_start_after_a_stop_with_no_database_in_place() {
    let roll_back = RollBack::begun().await;
    roll_back.copied();
    roll_back.moved("");
    roll_back.moved("-wal");
    roll_back.start_ends_it().await;
}

#[tokio::test]
async fn a_start_after_a_stop_before_the_journal_said_it_was_done() {
    let roll_back = RollBack::begun().await;
    roll_back.moved("");
    roll_back.moved("-wal");
    std::fs::copy(roll_back.copy(), roll_back.installation.database()).expect("copy");
    roll_back.start_ends_it().await;
}

/// The updater ended after the previous version ran again (RD-1650-26): the journal says that the
/// database is back, so this start leaves what was written since alone.
#[tokio::test]
async fn a_start_after_the_previous_version_ran_keeps_what_it_wrote() {
    const WRITTEN_SINCE: &str = "written_since";
    let roll_back = RollBack::begun().await;
    let installation = &roll_back.installation;
    roll_back.moved("");
    roll_back.moved("-wal");
    std::fs::copy(roll_back.copy(), installation.database()).expect("copy");
    let path = Journal::path(&installation.data());
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("journal")).expect("json");
    journal["restored"] = true.into();
    std::fs::write(&path, serde_json::to_vec(&journal).expect("json")).expect("journal");
    let database = Database::open(installation.database())
        .await
        .expect("the previous version's database");
    database
        .set_setting(WRITTEN_SINCE.to_owned(), true.into())
        .await
        .expect("setting");
    database.close().await.expect("close");

    let output = installation.start_on_the_store();
    roll_back.assert_nothing_lost(&output).await;
    let database = Database::open(installation.database())
        .await
        .expect("the previous version's database");
    let written = database.get_setting(WRITTEN_SINCE).await.expect("read");
    database.close().await.expect("close");
    assert_eq!(written, Some(true.into()), "{output}");
    let journal = Journal::read(&installation.data())
        .expect("journal")
        .expect("written");
    assert_eq!(journal.phase, Phase::RolledBack, "{output}");
}

/// The fault itself: the copy fails, and the starts after it. A copy that cannot be read fails
/// where a full disk does.
#[cfg(unix)]
#[tokio::test]
async fn a_copy_that_fails_costs_neither_the_database_nor_the_credentials() {
    use std::os::unix::fs::PermissionsExt as _;

    let roll_back = RollBack::begun().await;
    let installation = &roll_back.installation;
    let copy = roll_back.copy();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o000)).expect("lock");
    if std::fs::read(&copy).is_ok() {
        eprintln!("permissions do not hold for this user; nothing to prove");
        return;
    }
    // The first start takes the update back and fails; the later ones find that it failed.
    for _ in 0..3 {
        let output = installation.start();
        assert_eq!(
            std::fs::read_to_string(installation.database())
                .ok()
                .as_deref(),
            Some(NEW_DATABASE),
            "{output}"
        );
        assert!(roll_back.credential.exists(), "{output}");
    }

    // The recovery by hand, as docs/development.md describes it.
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).expect("unlock");
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(beside(installation, suffix));
    }
    std::fs::copy(&copy, installation.database()).expect("copy");
    std::fs::remove_file(Journal::path(&installation.data())).expect("journal");
    let output = installation.start_on_the_store();
    roll_back.assert_nothing_lost(&output).await;
}
