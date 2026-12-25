use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use url::Url;

mod stored_link;
mod system_keyring;
mod token_file;

pub(crate) use system_keyring::{Ask, KeyringRead, Reader, answer_token_read};

/// The paired address, beside the token.
const CONFIG_FILE: &str = "capture.json";

/// Service URL assumed when nothing has been paired yet.
pub(crate) const DEFAULT_SERVICE: &str = "http://127.0.0.1:8710";

/// How often the agent asks the service how it is doing.
///
/// One constant for both polls — the tray's health probe and the transfer summary. They stay
/// two loops on purpose, because the health check works before the agent is paired while the
/// summary needs the capture token, and the tray deliberately never reads the keyring itself.
/// The cadence, though, is shared: the icon and the line under it are read together, and two
/// constants in two files that "must match" is a promise nothing enforces (RD-109-09).
pub(crate) const STATUS_POLL_INTERVAL: Duration = Duration::from_secs(5);

pub(crate) struct Connection {
    pub service: Url,
    pub token: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct PublicConfig {
    service: Url,
}

pub(crate) fn save(service: &Url, token: &str, allow_insecure: bool) -> Result<()> {
    if token.trim().len() < 32 {
        bail!("capture token is unexpectedly short");
    }
    // Checked here rather than at the first request, so the answer arrives while somebody is
    // still looking at a terminal and can decide (RD-109-04).
    let service = checked_service(service.clone())?;
    ensure_transport_is_safe(&service, allow_insecure)?;
    save_in(&config_directory()?, &service, token, system_keyring::store)
}

/// The storing half of [`save`], with the directory and the keyring passed in for the tests.
fn save_in(
    directory: &std::path::Path,
    service: &Url,
    token: &str,
    into_keyring: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    // The token with its address first: until it is stored, the link before stays whole, and from
    // then on it counts, also when `capture.json` still names the address before.
    let link = stored_link::encode(service, token)?;
    token_file::store_token(directory, &link, into_keyring)?;
    write_public_config(directory, service)
}

/// Refuses a service address that would carry the capture token in the clear.
///
/// The token is a long-lived bearer credential: it rides on every five-second poll and for the
/// whole life of the event stream. Over loopback nothing but this machine sees it, and https
/// protects it anywhere else -- but plain http to a host on the network hands it to everything
/// between, and nothing used to say so (RD-109-04).
///
/// `allow_insecure` is the named way out, for a network somebody vouches for. It is not silent:
/// it writes a warning at pairing time and the agent writes one again on every start.
pub(crate) fn ensure_transport_is_safe(service: &Url, allow_insecure: bool) -> Result<()> {
    if service.scheme() == "https" || is_loopback(service) {
        return Ok(());
    }
    if allow_insecure {
        tracing::warn!(
            %service,
            "the capture token is sent unencrypted to this address; \
             --allow-insecure-service was given"
        );
        return Ok(());
    }
    bail!(
        "{service} is neither loopback nor https, so the capture token would travel the network \
         unencrypted on every request. Use an https address, or pass \
         --allow-insecure-service to accept that for a network you trust."
    )
}

/// Whether the address is this machine talking to itself.
fn is_loopback(service: &Url) -> bool {
    match service.host() {
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        // `localhost` resolves to a loopback address by specification, and a resolver that says
        // otherwise is a problem of its own rather than one this check can decide.
        Some(url::Host::Domain(name)) => {
            name.eq_ignore_ascii_case("localhost") || name.eq_ignore_ascii_case("localhost.")
        }
        None => false,
    }
}

/// Exit code for "the Click'n'Load port is already taken".
///
/// Distinct from a failure so a launcher can say "already running" instead of "could not be
/// started", because it is a state, not a fault: nothing but a capture agent binds 9666, so a
/// busy port means a Click'n'Load listener is already there — a second agent from autostart,
/// or JDownloader. Reporting that as a failed start sends people to the logs for a crash that
/// never happened. An agent of the same account that still holds the single-instance lock after the
/// wait ends the start with this code too (RD-1200-03).
///
/// The other such code, 10 for "not paired yet", is gone: an agent without a token runs
/// unlinked and offers its link page instead of ending (RD-1390-02).
pub(crate) const EXIT_PORT_BUSY: u8 = 11;

/// What the configuration holds for a run (RD-1680-03).
pub(crate) enum Found {
    Linked(Connection),
    /// There is no token: the agent is not linked yet.
    NoToken,
    /// The agent was linked, but the keyring is locked or cannot be reached right now.
    KeyringClosed,
}

/// Finds the connection for the running agent, whose `reader` keeps when it may ask.
pub(crate) fn find(
    reader: &Reader,
    service: Option<Url>,
    token: Option<String>,
    ask: Ask,
) -> Result<Found> {
    find_in(&config_directory()?, service, token, || reader.read(ask))
}

/// The body of [`find`], with the directory and the keyring passed in so a test brings its own.
///
/// The token given comes first, then the newest stored one: the private file while it is there
/// (`token_file`), otherwise the keyring. With a file the keyring is not read, so nothing asks.
/// A stored token goes to the address it was stored with (`stored_link`), unless the run was given
/// one: that is the person's own choice.
fn find_in(
    directory: &std::path::Path,
    service: Option<Url>,
    token: Option<String>,
    keyring: impl FnOnce() -> KeyringRead,
) -> Result<Found> {
    // Read before the token, never after it: the look may stand behind a dialog while the agent
    // is linked anew, and a bare token belongs to the address of before.
    let configured = read_public_config(directory);
    if let Some(token) = token.filter(|value| !value.trim().is_empty()) {
        let service = service_of(service, None, configured)?;
        let token = token.trim().to_owned();
        return Ok(Found::Linked(Connection { service, token }));
    }
    let stored = match token_file::read(directory) {
        Some(value) => KeyringRead::Token(value),
        None => keyring(),
    };
    let link = match stored {
        KeyringRead::Token(value) => stored_link::decode(&value),
        // Linking writes `capture.json` as well: without it there is no token to wait for, and a
        // host without any keyring gets its link page.
        KeyringRead::Closed if directory.join(CONFIG_FILE).exists() => {
            return Ok(Found::KeyringClosed);
        }
        KeyringRead::Closed | KeyringRead::Missing => None,
    };
    let Some(link) = link else {
        return Ok(Found::NoToken);
    };
    let service = service_of(service, link.service, configured)?;
    Ok(Found::Linked(Connection {
        service,
        token: link.token,
    }))
}

/// The connection of a one-shot command.
pub(crate) fn load(service: Option<Url>, token: Option<String>) -> Result<Connection> {
    load_from(&config_directory()?, service, token)
}

/// The body of [`load`], with the directory passed in so it can be driven in a test.
fn load_from(
    directory: &std::path::Path,
    service: Option<Url>,
    token: Option<String>,
) -> Result<Connection> {
    match find_in(directory, service, token, system_keyring::read)? {
        Found::Linked(connection) => Ok(connection),
        Found::NoToken => {
            bail!("capture token missing; run `rdownloader-capture configure --token-stdin`")
        }
        Found::KeyringClosed => bail!(
            "the system keyring is locked or not available, so the capture token cannot be \
             read; unlock it and try again"
        ),
    }
}

/// The service address of a run: the one given, the one `stored` with the token, the `configured`
/// one, or the default.
fn service_of(
    given: Option<Url>,
    stored: Option<Url>,
    configured: Result<Option<PublicConfig>>,
) -> Result<Url> {
    let service = match given {
        // `--service` and `RDOWNLOADER_SERVICE` have no way out of the rule (RD-1190-22): plain
        // http off this machine is accepted only from a pairing that said so.
        Some(explicit) => {
            let explicit = checked_service(explicit)?;
            ensure_transport_is_safe(&explicit, false).context(
                "--service and RDOWNLOADER_SERVICE take only https or loopback; for a network \
                 you trust, pair with `configure --allow-insecure-service` instead",
            )?;
            explicit
        }
        None => match stored {
            Some(stored) => stored,
            None => configured?.map_or_else(default_service, |config| config.service),
        },
    };
    // A pairing made with --allow-insecure-service keeps working; it says so on every start
    // rather than never, which is the whole difference.
    if ensure_transport_is_safe(&service, false).is_err() {
        tracing::warn!(
            %service,
            "the capture token is sent to this address unencrypted on every request; \
             pair again with an https address to stop that"
        );
    }
    Ok(service)
}

/// Parses [`DEFAULT_SERVICE`]; the literal is a compile-time constant, so this
/// cannot fail.
pub(crate) fn default_service() -> Url {
    Url::parse(DEFAULT_SERVICE).expect("static service URL")
}

/// The paired service URL, or `None` while the agent is unconfigured.
///
/// Unlike [`load`] this never touches the keyring: the tray only needs the host
/// for its status line, and a second lookup would risk a second macOS Keychain
/// prompt on top of the one the agent itself triggers.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn stored_service(explicit: Option<Url>) -> Option<Url> {
    let directory = config_directory().ok()?;
    stored_service_in(&directory, explicit)
}

/// The body of [`stored_service`], with the directory passed in so it can be driven in a test.
///
/// An address that cannot be used is `None` with a log line, not a value passed on: the tray
/// hands this straight to `open::that_detached`, which is the operating system's "open whatever
/// this is" (RD-109-05). The link page starts with it too (RD-1390-02).
pub(crate) fn stored_service_in(directory: &std::path::Path, explicit: Option<Url>) -> Option<Url> {
    let read = || -> Result<Option<Url>> {
        match explicit {
            Some(explicit) => Ok(Some(checked_service(explicit)?)),
            None => Ok(read_public_config(directory)?.map(|config| config.service)),
        }
    };
    match read() {
        Ok(service) => service,
        Err(error) => {
            tracing::warn!(%error, "the stored service address cannot be used");
            None
        }
    }
}

/// The page *About rDownloader* opens (RD-1260-08): Settings > About rDownloader of the app the
/// agent is paired with.
///
/// Built from the same address *Open rDownloader* opens, so it reaches nothing that entry would
/// not: a relative path joined onto an `http`/`https` address keeps its scheme and host. The
/// service's base path stays in front of it (RD-1250-09) also when the stored address lacks the
/// closing slash, which `Url::join` would otherwise read as a file name and replace.
pub(crate) fn about_page(service: &Url) -> Option<Url> {
    let mut base = service.clone();
    if !base.path().ends_with('/') {
        let path = format!("{}/", base.path());
        base.set_path(&path);
    }
    base.join("settings/about").ok()
}

pub(crate) fn config_directory() -> Result<PathBuf> {
    project_dirs().map(|paths| paths.config_dir().to_owned())
}

/// The agent's own directories: `rDownloader\Capture` under the roaming application data on
/// Windows, `org.rDownloader.Capture` on macOS, and `rdownloader-capture` — the binary's name —
/// under `$XDG_CONFIG_HOME` elsewhere. On Linux `ProjectDirs::from` drops the qualifier and the
/// organisation and keeps only the lowercased application, which made it the generic
/// `~/.config/capture` any other program may claim as well (RD-1430-08).
fn project_dirs() -> Result<ProjectDirs> {
    #[cfg(any(windows, target_os = "macos"))]
    let directories = ProjectDirs::from("org", "rDownloader", "Capture");
    #[cfg(not(any(windows, target_os = "macos")))]
    let directories = ProjectDirs::from_path(PathBuf::from("rdownloader-capture"));
    directories.context("locate capture directories")
}

/// The one place a service address is checked for being one this agent can speak to.
///
/// Three callers trusted `capture.json` to different depths and none of them checked this, which
/// is exactly why it happened nowhere: `save` wrote whatever it was given, `load` handed it to
/// `bearer_auth`, and the tray passed it to `open::that_detached` -- so whoever could write that
/// file decided what the operating system opened when somebody clicked **Open rDownloader**.
/// Everything that produces a service address now goes through here (RD-109-05).
fn checked_service(service: Url) -> Result<Url> {
    if !matches!(service.scheme(), "http" | "https") {
        bail!(
            "service address must be http or https, not {}: {service}",
            service.scheme()
        );
    }
    Ok(service)
}

/// Writes `capture.json` so a reader sees either the old content or the new one.
///
/// A direct `std::fs::write` truncates the file first, so an interruption -- a killed process, a
/// full disk, a power cut -- left a half-written `capture.json` behind. That file then failed to
/// parse, and the silent fallback in `load` quietly aimed the agent at whatever was listening
/// on the default loopback port (RD-109-05).
fn write_public_config(directory: &std::path::Path, service: &Url) -> Result<()> {
    let body = serde_json::to_vec_pretty(&PublicConfig {
        service: service.clone(),
    })?;
    write_atomically(directory, CONFIG_FILE, &body)
}

/// How long replacing one of the agent's files waits for a handle somebody else still holds on
/// Windows -- a virus scanner looking at the new file, a second agent reading it -- before it
/// fails (`rd_files::durable::rename`).
const RELEASE_WAIT: Duration = Duration::from_secs(5);

/// Replaces `name` in `directory` so a reader sees either the old content or the new one: written
/// and synced beside it as `<name>.tmp`, renamed over it and the folder synced, by
/// `rd_files::durable` like the update's and the restore's files (RD-1560-32; this was a copy
/// without the Windows wait). The agent's settings cache (RD-1180-01) and its update files are
/// written the same way.
pub(crate) fn write_atomically(directory: &std::path::Path, name: &str, body: &[u8]) -> Result<()> {
    rd_files::durable::write_atomically(&directory.join(name), body, RELEASE_WAIT)
}

/// Reads `capture.json`, telling "there is none" apart from "it cannot be read".
///
/// `Ok(None)` means only that no file exists, which is the unpaired case. Everything else --
/// truncated JSON, an address that is not a URL, a scheme this agent cannot use, an unreadable
/// file -- is an error and is reported as one. It used to be `.ok()`, which turned every one of
/// those into the default loopback address: an agent paired against a remote host then sent its
/// bearer token to whatever happened to be listening locally on 8710, without a word.
fn read_public_config(directory: &std::path::Path) -> Result<Option<PublicConfig>> {
    let path = directory.join(CONFIG_FILE);
    let content = match std::fs::read(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(anyhow::Error::new(error))
                .with_context(|| format!("read {}", path.display()));
        }
    };
    let config: PublicConfig = serde_json::from_slice(&content)
        .with_context(|| format!("{} is not a readable capture configuration", path.display()))?;
    Ok(Some(PublicConfig {
        service: checked_service(config.service)
            .with_context(|| format!("in {}", path.display()))?,
    }))
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
