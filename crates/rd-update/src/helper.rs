//! The update helper of a container installation (RD-1760-04): the note rDownloader leaves for the
//! machine that runs Docker, and what the helper there says back.
//!
//! rDownloader has no right to Docker and shows no command it would run. It writes a note of three
//! lines — an id, the time and the version from the signed manifest — into a folder mounted from
//! the host; the script made of `docker/update-helper/*.sh` takes it, runs the steps set down
//! *there*, and writes its state into a second folder, mounted read-only here. Without the two
//! folders there is no helper and nothing of this is offered.
//!
//! What is read back is held to a few fixed words, whoever wrote it: a file too long, a line
//! unknown or a word nobody agreed on is no answer. Text from the host never reaches the interface.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rd_core::{SignedDuration, Timestamp};

/// Where the image expects the two folders.
pub const ROOT: &str = "/update";
/// What this version and the helper have to agree on.
pub const PROTOCOL: u32 = 1;
/// How long a helper counts as present after its last sign of life; it gives one every minute.
pub const PRESENT_FOR: SignedDuration = SignedDuration::from_mins(5);
/// How long the helper takes a note; after that this side takes it back.
pub const NOTE_VALID_FOR: SignedDuration = SignedDuration::from_mins(10);
/// The most of a status file that is read.
const MAX_STATUS_BYTES: u64 = 4096;
const NOTE: &str = "update";

/// The two folders shared with the helper.
#[derive(Clone, Debug)]
pub struct Helper {
    request: PathBuf,
    status: PathBuf,
}

/// Whether an update could be asked for now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    Ready,
    /// No sign of life for [`PRESENT_FOR`], or none yet.
    Silent,
    /// The helper speaks another version of the protocol.
    Outdated,
    /// The helper refuses to run until its setup is put right; its `check` says what is wrong.
    Setup,
    /// An update or the daily run is at work.
    Busy,
    /// Too close to the daily run.
    QuietTime,
    /// Too soon after the last update, or too many in a day.
    RateLimit,
}

impl Readiness {
    /// The stable word for the interface.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Silent => "silent",
            Self::Outdated => "outdated",
            Self::Setup => "setup",
            Self::Busy => "busy",
            Self::QuietTime => "quiet_time",
            Self::RateLimit => "rate_limit",
        }
    }
}

/// The helper as it last described itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Presence {
    pub readiness: Readiness,
    /// Until when it starts nothing, for [`Readiness::QuietTime`] and [`Readiness::RateLimit`].
    pub until: Option<Timestamp>,
    pub seen: Option<Timestamp>,
}

/// Where a requested update stands on the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunState {
    /// Taken; waits for the daily run to end.
    Waiting,
    Running,
    RollingBack,
    Done,
    RolledBack,
    Failed,
}

/// The last update the helper was asked for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    /// The id of the note; empty when the helper could not read one.
    pub id: String,
    pub state: RunState,
    /// The stable code of why it failed, was refused or was rolled back.
    pub reason: Option<&'static str>,
    pub from: String,
    pub target: String,
    pub started: Timestamp,
    pub at: Timestamp,
}

impl Helper {
    /// The helper whose folders lie in `root`, [`ROOT`] in the image.
    #[must_use]
    pub fn at(root: &Path) -> Self {
        Self {
            request: root.join("request"),
            status: root.join("status"),
        }
    }

    /// Whether both folders are there, and with them the feature.
    #[must_use]
    pub fn configured(&self) -> bool {
        self.request.is_dir() && self.status.is_dir()
    }

    /// Whether an update could be asked for at `now`.
    #[must_use]
    pub fn presence(&self, now: Timestamp) -> Presence {
        let lines = self.read("helper");
        let seen = lines.as_ref().and_then(|lines| lines.time("seen"));
        let silent = Presence {
            readiness: Readiness::Silent,
            until: None,
            seen,
        };
        let (Some(lines), Some(at)) = (lines, seen) else {
            return silent;
        };
        if now - at > PRESENT_FOR {
            return silent;
        }
        let readiness = if lines.get("protocol") != Some(PROTOCOL.to_string().as_str()) {
            Readiness::Outdated
        } else {
            match lines.get("blocked").unwrap_or_default() {
                "" => Readiness::Ready,
                "busy" => Readiness::Busy,
                "quiet_time" => Readiness::QuietTime,
                "rate_limit" => Readiness::RateLimit,
                _ => Readiness::Setup,
            }
        };
        Presence {
            readiness,
            until: matches!(readiness, Readiness::QuietTime | Readiness::RateLimit)
                .then(|| lines.time("until"))
                .flatten(),
            seen,
        }
    }

    /// The last update the helper was asked for, `None` without one or for a file that says
    /// something nobody agreed on.
    #[must_use]
    pub fn last_run(&self) -> Option<Run> {
        let lines = self.read("run")?;
        let word = lines.get("state")?;
        let state = match word {
            "waiting" => RunState::Waiting,
            "running" => RunState::Running,
            "rolling_back" => RunState::RollingBack,
            "done" => RunState::Done,
            "rolled_back" => RunState::RolledBack,
            "failed" | "refused" => RunState::Failed,
            _ => return None,
        };
        let version = |name: &str| {
            lines
                .get(name)
                .filter(|version| crate::parse_version(version).is_some())
                .unwrap_or_default()
                .to_owned()
        };
        Some(Run {
            id: lines
                .get("id")
                .filter(|id| is_id(id))
                .unwrap_or_default()
                .to_owned(),
            state,
            reason: matches!(state, RunState::Failed | RunState::RolledBack)
                .then(|| reason_code(lines.get("reason").unwrap_or_default())),
            from: version("from"),
            target: version("target"),
            started: lines.time("started")?,
            at: lines.time("at")?,
        })
    }

    /// Leaves the note asking for `version`, in one step, so the helper never reads half of it.
    ///
    /// # Errors
    ///
    /// When `version` or `id` is not what the helper takes, or the folder cannot be written.
    pub fn ask(&self, id: &str, version: &str, now: Timestamp) -> std::io::Result<()> {
        let plain =
            crate::parse_version(version).is_some_and(|parsed| parsed.to_string() == version);
        if !plain || !is_id(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a version and an id the update helper takes",
            ));
        }
        let draft = self.request.join(".update.new");
        let mut file = std::fs::File::create(&draft)?;
        write!(
            file,
            "id={id}\nat={}\nversion={version}\n",
            now.unix_seconds()
        )?;
        file.sync_all()?;
        std::fs::rename(&draft, self.request.join(NOTE))
    }

    /// Whether the helper has not taken the note yet.
    #[must_use]
    pub fn note_waits(&self) -> bool {
        self.request.join(NOTE).exists()
    }

    /// Takes the note back; one the helper took meanwhile is none any more.
    ///
    /// # Errors
    ///
    /// When it is there and cannot be removed.
    pub fn withdraw(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.request.join(NOTE)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn read(&self, name: &str) -> Option<Lines> {
        let file = std::fs::File::open(self.status.join(name)).ok()?;
        let mut text = String::new();
        file.take(MAX_STATUS_BYTES).read_to_string(&mut text).ok()?;
        Some(Lines(text))
    }
}

/// `name=value` lines.
struct Lines(String);

impl Lines {
    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
    }

    fn time(&self, name: &str) -> Option<Timestamp> {
        Timestamp::from_unix_seconds(self.get(name)?.parse().ok()?)
    }
}

fn is_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The code the interface translates for a word of the helper's.
fn reason_code(word: &str) -> &'static str {
    match word {
        "busy" => "update.helper_busy",
        "quiet_time" => "update.helper_quiet_time",
        "rate_limit" => "update.helper_rate_limit",
        "expired" => "update.helper_silent",
        "not_newer" => "update.helper_not_newer",
        "failed_before" => "update.helper_failed_before",
        "pull_failed" => "update.helper_pull_failed",
        "not_published" => "update.helper_not_published",
        "version_pinned" => "update.helper_version_pinned",
        "compose_changed" => "update.helper_compose_changed",
        "setup" => "update.helper_setup",
        "start_failed" => "update.helper_start_failed",
        "not_healthy" => "update.helper_not_healthy",
        "schema_changed" => "update.helper_schema_changed",
        "rollback_failed" => "update.helper_rollback_failed",
        "interrupted" => "update.helper_interrupted",
        "script_failed" => "update.helper_script_failed",
        "script_timeout" => "update.helper_script_timeout",
        "version_unchanged" => "update.helper_version_unchanged",
        _ => "update.helper_refused",
    }
}

#[cfg(test)]
#[path = "helper_tests.rs"]
mod tests;
